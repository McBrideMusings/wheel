//! The remote listener: TLS with a self-signed certificate a client pins by fingerprint, the same
//! token check as the local listener, off unless `remote.listen` is set.

use crate::common;
use crate::common::{Scratch, Wheeld};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use rustls::pki_types::ServerName;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::tungstenite::Message;

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Wait until `log` says `daemon` is serving; fails when it exits first.
fn started(daemon: &mut Wheeld, log: &Path) {
    while !std::fs::read_to_string(log).is_ok_and(|t| t.contains("spaces restored")) {
        let exited = daemon.exited();
        assert!(exited.is_none(), "wheeld never started: {exited:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn start(dir: &Path, local: u16) -> Wheeld {
    start_as(dir, local, "wheel")
}

fn start_as(dir: &Path, local: u16, instance: &str) -> Wheeld {
    let log = dir.join("wheeld.log");
    let _ = std::fs::remove_file(&log);
    let mut daemon = Wheeld::spawn(
        Command::new(env!("CARGO_BIN_EXE_wheeld"))
        .args(["--listen", &format!("127.0.0.1:{local}")])
        .args(["--instance", instance])
        .arg("--support-dir")
        .arg(dir)
        .arg("--machine-file")
        .arg(dir.join("wheel.toml"))
        .env("WHEELD_WHERE_WAIT_MS", "500")
        .arg("--log-dir")
        .arg(dir)
        .stderr(Stdio::null()),
    );
    started(&mut daemon, &log);
    daemon
}

type Remote = tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>;

/// Connect over TLS pinning `fingerprint` and upgrade to a WebSocket at `/ws?<query>`.
async fn remote_ws(port: u16, fingerprint: &str, query: &str) -> anyhow::Result<Remote> {
    remote_socket(port, fingerprint, &format!("/ws?{query}")).await
}

/// The same at `target`, a path and its query.
async fn remote_socket(port: u16, fingerprint: &str, target: &str) -> anyhow::Result<Remote> {
    let config = wheel_proto::tls::pinned(fingerprint)?;
    let tcp = TcpStream::connect(("127.0.0.1", port)).await?;
    let tls = TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("localhost")?, tcp)
        .await?;
    let url = format!("wss://localhost:{port}{target}");
    let (ws, _) = tokio_tungstenite::client_async(url, tls).await?;
    Ok(ws)
}

/// The next frame of `ev` kind.
async fn next_event(ws: &mut Remote, ev: &str) -> anyhow::Result<serde_json::Value> {
    while let Some(msg) = ws.next().await {
        if let Message::Text(text) = msg? {
            let value: serde_json::Value = serde_json::from_str(&text)?;
            if value["ev"] == ev {
                return Ok(value);
            }
        }
    }
    anyhow::bail!("the connection closed before a {ev} frame")
}

/// Connect with `token` and return the daemon's reply to `status`.
async fn remote_status(port: u16, fingerprint: &str, token: &str) -> anyhow::Result<String> {
    let mut ws = remote_ws(port, fingerprint, &format!("token={token}")).await?;
    ws.send(Message::text(r#"{"op":"status","req":1}"#)).await?;
    Ok(next_event(&mut ws, "status").await?.to_string())
}

/// A frame sent to the daemon on the local listener, and the reply of kind `ev`.
async fn local_call(local: u16, token: &str, frame: &str, ev: &str) -> serde_json::Value {
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{local}/ws?token={token}"))
            .await
            .unwrap();
    ws.send(Message::text(frame)).await.unwrap();
    while let Some(msg) = ws.next().await {
        if let Message::Text(text) = msg.unwrap() {
            let value: serde_json::Value = serde_json::from_str(&text).unwrap();
            if value["ev"] == ev {
                return value;
            }
        }
    }
    panic!("no {ev} reply");
}

/// `remote_info`'s reply from the local listener.
async fn remote_info(local: u16, token: &str) -> serde_json::Value {
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{local}/ws?token={token}"))
            .await
            .unwrap();
    ws.send(Message::text(r#"{"op":"remote_info","req":1}"#))
        .await
        .unwrap();
    while let Some(msg) = ws.next().await {
        if let Message::Text(text) = msg.unwrap() {
            let value: serde_json::Value = serde_json::from_str(&text).unwrap();
            if value["ev"] == "remote" {
                return value;
            }
        }
    }
    panic!("no remote reply");
}

#[tokio::test]
async fn remote_listener_pins_the_certificate() {
    let dir = Scratch(std::env::temp_dir().join(format!("wheeld-remote-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let (local, remote) = (free_port(), free_port());
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!("[remote]\nlisten = \"127.0.0.1:{remote}\"\n"),
    )
    .unwrap();

    let daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let token = token.trim();
    let info = remote_info(local, token).await;
    assert_eq!(info["listen"], format!("127.0.0.1:{remote}"));
    assert_eq!(info["port"], remote);
    let fingerprint = info["fingerprint"].as_str().unwrap().to_string();
    assert_eq!(fingerprint.len(), 64);
    assert!(info["addresses"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a == "127.0.0.1"));

    let issued = local_call(local, token, r#"{"op":"pairing_issue","req":1}"#, "pairing").await;
    let pairing = issued["token"].as_str().unwrap().to_string();
    let mut phone = remote_ws(
        remote,
        &fingerprint,
        &format!("pair={pairing}&name=Test%20phone"),
    )
    .await
    .unwrap();
    let paired = next_event(&mut phone, "paired").await.unwrap();
    let credential = paired["credential"].as_str().unwrap().to_string();
    drop(phone);

    let status = remote_status(remote, &fingerprint, &credential)
        .await
        .unwrap();
    assert!(status.contains(r#""ev":"status""#), "{status}");

    let wrong_token = remote_status(remote, &fingerprint, "not-the-token").await;
    assert!(wrong_token.is_err(), "a wrong token was let in");

    let file_token = remote_status(remote, &fingerprint, token).await;
    assert!(
        file_token.is_err(),
        "the remote listener took the token file's token"
    );

    let wrong_pin = remote_status(remote, &"0".repeat(64), &credential).await;
    assert!(wrong_pin.is_err(), "a different fingerprint was accepted");

    drop(daemon);
    let daemon = start(&dir.0, local);
    let again = remote_info(local, token).await;
    assert_eq!(
        again["fingerprint"], fingerprint,
        "restart changed the certificate"
    );
    remote_status(remote, &fingerprint, &credential)
        .await
        .expect("a paired device reconnects after a restart without a new code");
    drop(daemon);
}

#[tokio::test]
async fn a_pairing_token_works_once_and_a_revoke_ends_only_that_device() {
    let dir = Scratch(std::env::temp_dir().join(format!("wheeld-pairing-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let (local, remote) = (free_port(), free_port());
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!("[remote]\nlisten = \"127.0.0.1:{remote}\"\n"),
    )
    .unwrap();
    let daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let token = token.trim();
    let info = remote_info(local, token).await;
    let fingerprint = info["fingerprint"].as_str().unwrap().to_string();

    let issue = || async {
        local_call(local, token, r#"{"op":"pairing_issue","req":1}"#, "pairing").await["token"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (first, second) = (issue().await, issue().await);
    let mut one = remote_ws(remote, &fingerprint, &format!("pair={first}&name=One"))
        .await
        .unwrap();
    let one_credential = next_event(&mut one, "paired").await.unwrap()["credential"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        remote_ws(remote, &fingerprint, &format!("pair={first}&name=Copy"))
            .await
            .is_err(),
        "a second phone presenting the same token was let in"
    );
    let mut two = remote_ws(remote, &fingerprint, &format!("pair={second}&name=Two"))
        .await
        .unwrap();
    let two_credential = next_event(&mut two, "paired").await.unwrap()["credential"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        remote_ws(remote, &fingerprint, "pair=not-issued&name=x")
            .await
            .is_err(),
        "a token nobody issued was let in"
    );

    let devices = local_call(local, token, r#"{"op":"device_list","req":1}"#, "devices").await;
    let list = devices["devices"].as_array().unwrap();
    assert_eq!(list.len(), 2, "{devices}");
    assert_eq!(list[0]["name"], "One");
    let one_id = list[0]["id"].as_str().unwrap().to_string();
    // A terminal stream device One holds ends with the device too.
    let term = local_call(local, token, r#"{"op":"term_open","req":1,"cols":80,"rows":24}"#, "term_opened").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let mut one_term = remote_socket(remote, &fingerprint, &format!("/term/{term}?token={one_credential}")).await.unwrap();
    let attached = one_term.next().await.unwrap().unwrap();
    assert!(attached.to_text().unwrap().contains(r#""type":"attached""#), "{attached:?}");

    local_call(
        local,
        token,
        &format!(r#"{{"op":"device_revoke","req":1,"id":"{one_id}"}}"#),
        "ok",
    )
    .await;
    let closed = tokio::time::timeout(common::HANG, async {
        while let Some(msg) = one.next().await {
            if msg.is_err() {
                break;
            }
        }
    })
    .await;
    assert!(
        closed.is_ok(),
        "the revoked device's connection stayed open"
    );
    let term_closed = tokio::time::timeout(common::HANG, async {
        while let Some(Ok(frame)) = one_term.next().await {
            if frame.is_close() {
                break;
            }
        }
    })
    .await;
    assert!(term_closed.is_ok(), "the revoked device's terminal stream stayed open");
    assert!(remote_status(remote, &fingerprint, &one_credential)
        .await
        .is_err());
    remote_status(remote, &fingerprint, &two_credential)
        .await
        .expect("the other device stays paired");
    // A paired phone does not own the Mac's windows or its pairing: those ops are the machine's.
    two.send(Message::text(r#"{"op":"window_offer"}"#))
        .await
        .unwrap();
    two.send(Message::text(r#"{"op":"window","req":9,"command":"ls"}"#))
        .await
        .unwrap();
    let refusal = loop {
        let frame = next_event(&mut two, "error").await.unwrap();
        if frame["req"] == 9 {
            break frame;
        }
    };
    assert!(
        refusal["message"]
            .as_str()
            .unwrap()
            .contains("managed from the machine"),
        "{refusal}"
    );
    let _ = two.close(None).await;
    drop(daemon);
}

#[tokio::test]
async fn a_cancelled_pairing_token_is_refused() {
    let dir = Scratch(std::env::temp_dir().join(format!("wheeld-cancel-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let (local, remote) = (free_port(), free_port());
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!("[remote]\nlisten = \"127.0.0.1:{remote}\"\n"),
    )
    .unwrap();
    let daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let token = token.trim();
    let fingerprint = remote_info(local, token).await["fingerprint"]
        .as_str()
        .unwrap()
        .to_string();
    let issue = || async {
        local_call(local, token, r#"{"op":"pairing_issue","req":1}"#, "pairing").await["token"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (first, second) = (issue().await, issue().await);
    let frame = format!(r#"{{"op":"pairing_cancel","req":2,"token":"{first}"}}"#);
    local_call(local, token, &frame, "ok").await;
    let refused = remote_ws(remote, &fingerprint, &format!("pair={first}&name=Late")).await;
    assert!(
        refused.is_err() || next_event(&mut refused.unwrap(), "paired").await.is_err(),
        "a cancelled token paired a device"
    );
    // Only the named token is gone.
    let mut phone = remote_ws(remote, &fingerprint, &format!("pair={second}&name=Other"))
        .await
        .unwrap();
    next_event(&mut phone, "paired")
        .await
        .expect("a token that was not cancelled pairs");
    // A paired phone cannot cancel tokens: that is the machine's.
    let mut cancel = phone;
    let frame = format!(
        r#"{{"op":"pairing_cancel","req":7,"token":"{fresh}"}}"#,
        fresh = issue().await
    );
    cancel.send(Message::text(frame)).await.unwrap();
    let refusal = loop {
        let frame = next_event(&mut cancel, "error").await.unwrap();
        if frame["req"] == 7 {
            break frame;
        }
    };
    assert!(refusal["message"]
        .as_str()
        .unwrap()
        .contains("managed from the machine"));
    drop(daemon);
}

#[tokio::test]
async fn nothing_listens_remotely_when_unset() {
    let dir =
        Scratch(std::env::temp_dir().join(format!("wheeld-remote-off-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let (local, other) = (free_port(), free_port());
    let daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let info = remote_info(local, token.trim()).await;
    assert!(info["listen"].is_null(), "{info}");
    assert_eq!(info["fingerprint"], "");
    assert!(!dir.0.join("remote-cert.pem").exists());
    assert!(TcpStream::connect(("127.0.0.1", other)).await.is_err());
    drop(daemon);
}

#[tokio::test]
async fn another_instance_never_binds_the_default_instances_listener() {
    let dir =
        Scratch(std::env::temp_dir().join(format!("wheeld-remote-dev-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let port = free_port();
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!("[remote]\nlisten = \"127.0.0.1:{port}\"\n"),
    )
    .unwrap();
    let local = free_port();
    let daemon = start_as(&dir.0, local, "wheel-dev");
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let info = remote_info(local, token.trim()).await;
    assert!(info["listen"].is_null(), "{info}");
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    drop(daemon);
}

/// A daemon given its own support directory while reading the default machine file (a hand-run
/// build) is a throwaway: it never binds the machine's remote listener.
#[tokio::test]
async fn a_throwaway_daemon_never_binds_the_machines_listener() {
    let dir = Scratch(
        std::env::temp_dir().join(format!("wheeld-remote-throwaway-{}", std::process::id())),
    );
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(dir.0.join(".wheel")).unwrap();
    let machine = dir.0.join(".wheel/wheel.toml");
    let port = free_port();
    std::fs::write(&machine, format!("[remote]\nlisten = \"127.0.0.1:{port}\"\n")).unwrap();
    let local = free_port();
    let log = dir.0.join("wheeld.log");
    let mut daemon = Wheeld::spawn(
        Command::new(env!("CARGO_BIN_EXE_wheeld"))
        .args(["--listen", &format!("127.0.0.1:{local}")])
        .arg("--support-dir")
        .arg(&dir.0)
        .arg("--log-dir")
        .arg(&dir.0)
        .env("HOME", &dir.0)
        .env("WHEELD_WHERE_WAIT_MS", "500")
        .stderr(Stdio::null()),
    );
    started(&mut daemon, &log);
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains(&machine.display().to_string()), "{text}");
    assert!(text.contains("throwaway=true"), "{text}");
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let info = remote_info(local, token.trim()).await;
    assert!(info["listen"].is_null(), "{info}");
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    drop(daemon);
}

#[tokio::test]
async fn another_instance_binds_its_own_listener() {
    let dir =
        Scratch(std::env::temp_dir().join(format!("wheeld-remote-dev2-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let port = free_port();
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!("[remote.wheel-dev]\nlisten = \"127.0.0.1:{port}\"\n"),
    )
    .unwrap();
    let local = free_port();
    let daemon = start_as(&dir.0, local, "wheel-dev");
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let info = remote_info(local, token.trim()).await;
    assert_eq!(info["listen"], format!("127.0.0.1:{port}"), "{info}");
    drop(daemon);
}

#[tokio::test]
async fn a_listener_that_cannot_bind_is_reported_not_called_off() {
    let dir =
        Scratch(std::env::temp_dir().join(format!("wheeld-remote-taken-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!("[remote]\nlisten = \"127.0.0.1:{port}\"\n"),
    )
    .unwrap();
    let local = free_port();
    let daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let info = remote_info(local, token.trim()).await;
    assert_eq!(info["listen"], format!("127.0.0.1:{port}"));
    assert!(
        info["problem"].as_str().unwrap().contains("binding"),
        "{info}"
    );
    drop(daemon);
}

#[tokio::test]
async fn a_peer_presenting_wrong_tokens_is_refused_even_with_a_right_one() {
    let dir = Scratch(
        std::env::temp_dir().join(format!("wheeld-remote-throttle-{}", std::process::id())),
    );
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let (local, remote) = (free_port(), free_port());
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!("[remote]\nlisten = \"127.0.0.1:{remote}\"\n"),
    )
    .unwrap();
    let daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let token = token.trim();
    let info = remote_info(local, token).await;
    let fingerprint = info["fingerprint"].as_str().unwrap().to_string();
    let pairing = local_call(local, token, r#"{"op":"pairing_issue","req":1}"#, "pairing").await
        ["token"]
        .as_str()
        .unwrap()
        .to_string();

    let earlier = local_call(local, token, r#"{"op":"pairing_issue","req":2}"#, "pairing").await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let mut phone = remote_ws(remote, &fingerprint, &format!("pair={earlier}&name=Phone")).await.unwrap();
    let credential = next_event(&mut phone, "paired").await.unwrap()["credential"].as_str().unwrap().to_string();
    drop(phone);

    for _ in 0..5 {
        let refused = remote_ws(remote, &fingerprint, "token=wrong")
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("401"), "{refused}");
    }
    let blocked = remote_ws(remote, &fingerprint, &format!("pair={pairing}&name=Late"))
        .await
        .unwrap_err();
    assert!(blocked.to_string().contains("429"), "{blocked}");
    let wrong = remote_ws(remote, &fingerprint, "token=wrong").await.unwrap_err();
    assert!(wrong.to_string().contains("429"), "{wrong}");
    // The paired phone shares the blocked address and is still let in.
    let mut phone = remote_ws(remote, &fingerprint, &format!("token={credential}")).await.unwrap();
    phone.send(Message::text(r#"{"op":"status","req":3}"#)).await.unwrap();
    next_event(&mut phone, "status").await.unwrap();
    drop(daemon);
}

#[tokio::test]
async fn a_peer_past_its_connection_share_waits_and_past_its_line_is_closed() {
    use tokio::io::AsyncReadExt;
    let dir =
        Scratch(std::env::temp_dir().join(format!("wheeld-remote-cap-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let (local, remote) = (free_port(), free_port());
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!("[remote]\nlisten = \"127.0.0.1:{remote}\"\n"),
    )
    .unwrap();
    let daemon = start(&dir.0, local);

    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let token = token.trim();
    let fingerprint = remote_info(local, token).await["fingerprint"].as_str().unwrap().to_string();

    // Sockets that never start a handshake each hold a place until the daemon's 10s timeout.
    let mut held = Vec::new();
    for _ in 0..16 {
        held.push(TcpStream::connect(("127.0.0.1", remote)).await.unwrap());
    }
    // The listener accepts in connect order, so the next 128 fill the line behind the sixteen above.
    for _ in 0..127 {
        held.push(TcpStream::connect(("127.0.0.1", remote)).await.unwrap());
    }
    // The 128th in line, a real client, is not served while the sixteen are held.
    // Its credential is no device's, so being served reads as a 401.
    let mut waiting = Box::pin(remote_ws(remote, &fingerprint, "token=nobody"));
    let early = tokio::time::timeout(Duration::from_millis(500), &mut waiting).await;
    assert!(early.is_err(), "the 17th connection from one peer was served at once");

    let mut over = TcpStream::connect(("127.0.0.1", remote)).await.unwrap();
    let mut byte = [0u8; 1];
    let closed = tokio::time::timeout(Duration::from_secs(5), over.read(&mut byte)).await;
    assert!(
        matches!(closed, Ok(Ok(0)) | Ok(Err(_))),
        "a connection past the line stayed open: {closed:?}"
    );

    // Places come back when their sockets close, and the line is served.
    drop(held);
    let served = tokio::time::timeout(Duration::from_secs(5), waiting).await;
    let served = served.map(|r| r.map(drop).map_err(|e| e.to_string()));
    assert!(
        matches!(&served, Ok(Err(e)) if e.contains("401")),
        "the waiting connection was not served: {served:?}"
    );
    drop(daemon);
}

#[tokio::test]
async fn a_paired_device_is_not_held_to_a_strangers_connection_share() {
    let dir = Scratch(std::env::temp_dir().join(format!("wheeld-remote-paired-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let (local, remote) = (free_port(), free_port());
    std::fs::write(dir.0.join("wheel.toml"), format!("[remote]\nlisten = \"127.0.0.1:{remote}\"\n")).unwrap();
    let daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let token = token.trim();
    let fingerprint = remote_info(local, token).await["fingerprint"].as_str().unwrap().to_string();
    let issued = local_call(local, token, r#"{"op":"pairing_issue","req":1}"#, "pairing").await;
    let pairing = issued["token"].as_str().unwrap();
    let mut pairer = remote_ws(remote, &fingerprint, &format!("pair={pairing}&name=Mac")).await.unwrap();
    let credential = next_event(&mut pairer, "paired").await.unwrap()["credential"].as_str().unwrap().to_string();
    drop(pairer);

    // As after a restart: nothing held, and many dialled at once, each past TLS before it names
    // itself. More than the 16 a stranger may hold, the 64 the listener holds, and both together.
    let query = format!("token={credential}");
    let dials = (0..120).map(|_| async {
        let mut ws = remote_ws(remote, &fingerprint, &query).await.expect("refused");
        ws.send(Message::text(r#"{"op":"status","req":1}"#)).await.unwrap();
        next_event(&mut ws, "status").await.unwrap();
        ws
    });
    let held = tokio::time::timeout(Duration::from_secs(30), futures_util::future::join_all(dials))
        .await
        .expect("a paired device's connections were not all served");
    assert_eq!(held.len(), 120);
    drop(daemon);
}

type Local = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;

/// Send `frame` on the local listener and return the first reply carrying `"req":<req>`.
async fn local_req(ws: &mut Local, frame: serde_json::Value) -> serde_json::Value {
    let req = frame["req"].clone();
    ws.send(Message::text(frame.to_string())).await.unwrap();
    while let Some(msg) = ws.next().await {
        if let Message::Text(text) = msg.unwrap() {
            let value: serde_json::Value = serde_json::from_str(&text).unwrap();
            if value["req"] == req {
                return value;
            }
        }
    }
    panic!("no reply to {req}");
}

/// `local_req` for a request a scripted peer answers while it waits. An error reply while the peer
/// still waits fails the test: wheeld is not going to send the frame the peer waits for.
async fn local_req_after(
    ws: &mut Local,
    frame: serde_json::Value,
    peer: impl std::future::Future<Output = ()>,
) -> serde_json::Value {
    let (reply, peer) = (local_req(ws, frame), std::pin::pin!(peer));
    let reply = std::pin::pin!(reply);
    match futures_util::future::select(peer, reply).await {
        futures_util::future::Either::Left(((), reply)) => reply.await,
        futures_util::future::Either::Right((reply, peer)) => {
            assert_ne!(reply["ev"], "error", "{reply}");
            peer.await;
            reply
        }
    }
}

/// Offer to render, and return once wheeld has taken the offer. wheeld answers nothing to it but
/// handles one connection's frames in order, so the reply to a `status` sent after it is the proof.
async fn offer_render<S>(ws: &mut S, kind: &str)
where
    S: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
        + futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    let offer = serde_json::json!({"op":"render_offer","kind":kind});
    ws.send(Message::text(offer.to_string())).await.unwrap();
    ws.send(Message::text(r#"{"op":"status","req":0}"#)).await.unwrap();
    while let Some(msg) = ws.next().await {
        if let Message::Text(text) = msg.unwrap() {
            let value: serde_json::Value = serde_json::from_str(&text).unwrap();
            if value["ev"] == "status" && value["req"] == 0 {
                return;
            }
        }
    }
    panic!("the connection closed before wheeld took the {kind} offer");
}

#[tokio::test]
async fn page_commands_reach_the_phone_while_it_is_attached() {
    let dir = Scratch(std::env::temp_dir().join(format!("wheeld-phone-page-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let (local, remote) = (free_port(), free_port());
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!("[remote]\nlisten = \"127.0.0.1:{remote}\"\n"),
    )
    .unwrap();
    let _daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let token = token.trim();
    let fingerprint = remote_info(local, token).await["fingerprint"]
        .as_str()
        .unwrap()
        .to_string();

    let (mut cli, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{local}/ws?token={token}"))
            .await
            .unwrap();
    let space = local_req(
        &mut cli,
        serde_json::json!({"op":"space_create","req":1,"cwd":project.to_str().unwrap()}),
    )
    .await;
    assert_eq!(space["ev"], "created", "{space}");
    let status = local_req(&mut cli, serde_json::json!({"op":"status","req":2})).await;
    let status: wheel_proto::ServerMsg = serde_json::from_value(status).unwrap();
    let wheel_proto::ServerMsg::Status { spaces, .. } = status else {
        panic!("expected status");
    };
    let pane = wheeld::spaces::first_pane(&spaces[0].root).to_string();
    let set = local_req(
        &mut cli,
        serde_json::json!({"op":"pane_set_kind","req":3,"pane":pane,"kind":"browser","url":"https://example.com/"}),
    )
    .await;
    assert_eq!(set["ev"], "ok", "{set}");

    let inspect = |req: u64, on: &str| {
        serde_json::json!({"op":"pane_inspect","req":req,"pane":pane,"action":"eval","arg":"1+1","on":on})
    };

    // No phone attached: the command says so, without waiting.
    let refused = local_req(&mut cli, inspect(10, "phone")).await;
    assert_eq!(refused["message"], "the phone is not attached", "{refused}");
    let refused = local_req(&mut cli, inspect(11, "tablet")).await;
    assert!(refused["message"].as_str().unwrap().contains("mac or phone"), "{refused}");

    // Pair a phone, which offers to render and draws its own page.
    let issued = local_call(local, token, r#"{"op":"pairing_issue","req":1}"#, "pairing").await;
    let pairing = issued["token"].as_str().unwrap();
    let mut phone = remote_ws(remote, &fingerprint, &format!("pair={pairing}&name=Test%20phone"))
        .await
        .unwrap();
    next_event(&mut phone, "paired").await.unwrap();
    offer_render(&mut phone, "phone").await;

    let console = |req: u64, reset: bool, text: &str| {
        serde_json::json!({"op":"pane_console","req":req,"pane":pane,"reset":reset,
            "entries":[{"time":req,"level":"log","text":text}]})
    };

    let mac = local_req(&mut cli, inspect(13, "mac")).await;
    assert!(mac["message"].as_str().unwrap().contains("no client is connected"), "{mac}");

    // The command reaches the phone and its answer comes back.
    let asked = local_req_after(&mut cli, inspect(15, "phone"), async {
        let req = next_event(&mut phone, "inspect_pane").await.unwrap();
        assert_eq!(req["pane"], pane);
        assert_eq!(req["action"], "eval");
        phone
            .send(Message::text(
                serde_json::json!({"op":"inspected","id":req["id"],"text":"2"}).to_string(),
            ))
            .await
            .unwrap();
    })
    .await;
    assert_eq!(asked["text"], "2", "{asked}");

    // Each side's page keeps its own console: the Mac app's connection reports the Mac's, the
    // phone's the phone's, and a page load on one leaves the other's.
    let read = |req: u64, on: &str| serde_json::json!({"op":"pane_console_read","req":req,"pane":pane,"on":on});
    let texts = |reply: &serde_json::Value| -> Vec<String> {
        reply["entries"].as_array().unwrap().iter().map(|e| e["text"].as_str().unwrap().to_string()).collect()
    };
    // A connection that never offered to render has no side, so its report is refused.
    let refused = local_req(&mut cli, console(19, true, "from nobody")).await;
    assert!(refused["message"].as_str().unwrap().contains("render_offer"), "{refused}");
    let (mut mac, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{local}/ws?token={token}"))
            .await
            .unwrap();
    offer_render(&mut mac, "mac").await;
    assert_eq!(local_req(&mut mac, console(20, true, "from mac")).await["ev"], "ok");
    phone.send(Message::text(console(21, true, "from phone").to_string())).await.unwrap();
    next_event(&mut phone, "ok").await.unwrap();
    assert_eq!(texts(&local_req(&mut cli, read(22, "phone")).await), ["from phone"]);
    assert_eq!(texts(&local_req(&mut cli, read(23, "mac")).await), ["from mac"]);
    assert_eq!(
        texts(&local_req(&mut cli, serde_json::json!({"op":"pane_console_read","req":24,"pane":pane})).await),
        ["from mac"],
        "no `on` reads the Mac's"
    );
    assert_eq!(local_req(&mut mac, console(25, true, "mac reloaded")).await["ev"], "ok");
    assert_eq!(texts(&local_req(&mut cli, read(26, "phone")).await), ["from phone"]);
    let bad = local_req(&mut cli, read(27, "tablet")).await;
    assert!(bad["message"].as_str().unwrap().contains("mac or phone"), "{bad}");

    assert_eq!(texts(&local_req(&mut cli, read(29, "mac")).await), ["mac reloaded"]);

    // The app suspends: the connection closes and the command fails at once.
    drop(phone);
    let started = Instant::now();
    let gone = loop {
        let reply = local_req(&mut cli, inspect(17, "phone")).await;
        if reply["message"] == "the phone is not attached" || started.elapsed() > common::HANG {
            break reply;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(gone["message"], "the phone is not attached", "{gone}");
}

/// The next frame on a local connection whose `ev` is `ev`, or None within `wait`.
async fn local_event(ws: &mut Local, ev: &str, wait: Duration) -> Option<serde_json::Value> {
    tokio::time::timeout(wait, async {
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(text) = msg {
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                if value["ev"] == ev {
                    return Some(value);
                }
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
}

#[tokio::test]
async fn a_page_command_moves_the_one_browser_it_names_and_typed_text_moves_none() {
    let dir = Scratch(std::env::temp_dir().join(format!("wheeld-phone-open-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let (local, remote) = (free_port(), free_port());
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!("[remote]\nlisten = \"127.0.0.1:{remote}\"\n"),
    )
    .unwrap();
    let _daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let token = token.trim();
    let fingerprint = remote_info(local, token).await["fingerprint"]
        .as_str()
        .unwrap()
        .to_string();
    let connect = || async {
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{local}/ws?token={token}"))
            .await
            .unwrap()
            .0
    };
    let mut cli = connect().await;
    let space = local_req(
        &mut cli,
        serde_json::json!({"op":"space_create","req":1,"cwd":project.to_str().unwrap()}),
    )
    .await;
    assert_eq!(space["ev"], "created", "{space}");
    let status = local_req(&mut cli, serde_json::json!({"op":"status","req":2})).await;
    let status: wheel_proto::ServerMsg = serde_json::from_value(status).unwrap();
    let wheel_proto::ServerMsg::Status { spaces, .. } = status else {
        panic!("expected status");
    };
    let pane = wheeld::spaces::first_pane(&spaces[0].root).to_string();
    let set = local_req(
        &mut cli,
        serde_json::json!({"op":"pane_set_kind","req":3,"pane":pane,"kind":"browser","url":"https://example.test/"}),
    )
    .await;
    assert_eq!(set["ev"], "ok", "{set}");
    let open = |req: u64, text: &str, on: Option<&str>| {
        let mut frame = serde_json::json!({"op":"pane_browser_open","req":req,"pane":pane,"text":text});
        if let Some(on) = on {
            frame["on"] = on.into();
        }
        frame
    };

    // The Mac app: a local connection that offers to render.
    let mut mac = connect().await;
    offer_render(&mut mac, "mac").await;

    // With no `on`, wheeld only resolves the text and replies; no browser is asked.
    let opened = local_req(&mut cli, open(4, "example.test/a b", None)).await;
    assert_eq!(opened["ev"], "opened", "{opened}");
    assert_eq!(opened["url"], "https://example.test/a%20b", "{opened}");
    assert!(local_event(&mut mac, "inspect_pane", Duration::from_millis(100)).await.is_none());

    // With `on` mac, the Mac's browser is asked to go to the resolved page.
    let opened = local_req_after(&mut cli, open(5, "example.test/two", Some("mac")), async {
        let asked = local_event(&mut mac, "inspect_pane", common::HANG)
            .await
            .expect("the Mac was asked");
        assert_eq!(asked["pane"], pane);
        assert_eq!(asked["action"], "open");
        assert_eq!(asked["arg"], "https://example.test/two");
        mac.send(Message::text(
            serde_json::json!({"op":"inspected","id":asked["id"],"text":""}).to_string(),
        ))
        .await
        .unwrap();
    })
    .await;
    assert_eq!(opened["ev"], "opened", "{opened}");
    assert_eq!(opened["url"], "https://example.test/two", "{opened}");

    // With `on` phone and no phone attached, it fails; nothing is sent to the Mac.
    let refused = local_req(&mut cli, open(6, "example.test/three", Some("phone"))).await;
    assert_eq!(refused["message"], "the phone is not attached", "{refused}");
    assert!(local_event(&mut mac, "inspect_pane", Duration::from_millis(100)).await.is_none());

    // A paired phone is asked, and the Mac is not.
    let issued = local_call(local, token, r#"{"op":"pairing_issue","req":1}"#, "pairing").await;
    let pairing = issued["token"].as_str().unwrap();
    let mut phone = remote_ws(remote, &fingerprint, &format!("pair={pairing}&name=Test%20phone"))
        .await
        .unwrap();
    next_event(&mut phone, "paired").await.unwrap();
    offer_render(&mut phone, "phone").await;
    let opened = local_req_after(&mut cli, open(7, "example.test/four", Some("phone")), async {
        let asked = next_event(&mut phone, "inspect_pane").await.unwrap();
        assert_eq!(asked["action"], "open");
        assert_eq!(asked["arg"], "https://example.test/four");
        phone
            .send(Message::text(
                serde_json::json!({"op":"inspected","id":asked["id"],"text":""}).to_string(),
            ))
            .await
            .unwrap();
    })
    .await;
    assert_eq!(opened["url"], "https://example.test/four", "{opened}");
    assert!(local_event(&mut mac, "inspect_pane", Duration::from_millis(100)).await.is_none());

    // `where --on phone` asks the phone alone, and `pane_info` asks the Mac and each phone at
    // once, naming the phone by its device.
    let answer = |text: &str| text.to_string();
    let found = local_req_after(
        &mut cli,
        serde_json::json!({"op":"pane_inspect","req":20,"pane":pane,"action":"where","on":"phone"}),
        async {
            let asked = next_event(&mut phone, "inspect_pane").await.unwrap();
            assert_eq!(asked["action"], "where");
            assert!(asked["arg"].is_null(), "{asked}");
            phone
                .send(Message::text(
                    serde_json::json!({"op":"inspected","id":asked["id"],
                        "text":answer(r#"{"url":"https://phone.example/p","title":"Phone page"}"#)})
                    .to_string(),
                ))
                .await
                .unwrap();
        },
    )
    .await;
    assert_eq!(found["text"], "https://phone.example/p\tPhone page", "{found}");
    assert!(local_event(&mut mac, "inspect_pane", Duration::from_millis(100)).await.is_none());
    let info = local_req_after(
        &mut cli,
        serde_json::json!({"op":"pane_info","req":21,"pane":pane}),
        async {
            let asked = local_event(&mut mac, "inspect_pane", common::HANG)
                .await
                .expect("the Mac was asked");
            assert_eq!(asked["action"], "where");
            mac.send(Message::text(
                serde_json::json!({"op":"inspected","id":asked["id"],
                    "text":r#"{"url":"https://mac.example/m","title":"Mac page"}"#})
                .to_string(),
            ))
            .await
            .unwrap();
            let asked = next_event(&mut phone, "inspect_pane").await.unwrap();
            assert_eq!(asked["action"], "where");
            phone
                .send(Message::text(
                    serde_json::json!({"op":"inspected","id":asked["id"],
                        "text":r#"{"url":"https://phone.example/q","title":""}"#})
                    .to_string(),
                ))
                .await
                .unwrap();
        },
    )
    .await;
    let fields: Vec<(String, String)> = info["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["label"].as_str().unwrap().to_string(), f["value"].as_str().unwrap().to_string()))
        .collect();
    let of = |label: &str| fields.iter().find(|(l, _)| l == label).map(|(_, v)| v.as_str());
    assert_eq!(of("Home"), Some("https://example.test/"), "{fields:?}");
    assert_eq!(of("Mac"), Some("https://mac.example/m (Mac page)"), "{fields:?}");
    assert_eq!(of("Phone Test phone"), Some("https://phone.example/q"), "{fields:?}");

    // A Mac and a phone that both stay silent are each given up on.
    let silent = local_req(&mut cli, serde_json::json!({"op":"pane_info","req":22,"pane":pane})).await;
    let texts: Vec<String> = silent["fields"].as_array().unwrap().iter()
        .filter(|f| f["label"] == "Mac" || f["label"] == "Phone Test phone")
        .map(|f| f["value"].as_str().unwrap().to_string()).collect();
    assert_eq!(texts, ["no answer within 500ms", "no answer within 500ms"], "{silent}");
    // The unanswered asks sit in each connection's queue; read them so later checks see only their own.
    assert!(local_event(&mut mac, "inspect_pane", common::HANG).await.is_some());
    next_event(&mut phone, "inspect_pane").await.unwrap();

    // Text no pane may open is refused before any browser is asked.
    let bad = local_req(&mut cli, open(8, "mailto:a@b.com", Some("mac"))).await;
    assert!(bad["message"].as_str().unwrap().contains("mailto:a@b.com"), "{bad}");
    assert!(local_event(&mut mac, "inspect_pane", Duration::from_millis(100)).await.is_none());
}

/// What the fake Apple push service received: the request path, its headers and its body.
struct Pushed {
    path: String,
    headers: std::collections::HashMap<String, String>,
    body: serde_json::Value,
}

/// An HTTP/2 server in cleartext that records every push and answers 410 `Unregistered` for a
/// token that starts with `dead`, 200 for any other.
async fn fake_apns() -> (u16, tokio::sync::mpsc::UnboundedReceiver<Pushed>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let (tcp, _) = listener.accept().await.unwrap();
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut conn = h2::server::handshake(tcp).await.unwrap();
                while let Some(Ok((request, mut respond))) = conn.accept().await {
                    let tx = tx.clone();
                    tokio::spawn(async move {
                        let (parts, mut body) = request.into_parts();
                        let mut bytes = Vec::new();
                        while let Some(chunk) = body.data().await {
                            let chunk = chunk.unwrap();
                            let _ = body.flow_control().release_capacity(chunk.len());
                            bytes.extend_from_slice(&chunk);
                        }
                        let path = parts.uri.path().to_string();
                        let dead = path.starts_with("/3/device/dead");
                        let headers = parts
                            .headers
                            .iter()
                            .map(|(k, v)| (k.to_string(), v.to_str().unwrap().to_string()))
                            .collect();
                        let _ = tx.send(Pushed {
                            path,
                            headers,
                            body: serde_json::from_slice(&bytes).unwrap(),
                        });
                        let status = if dead { 410 } else { 200 };
                        let response = http::Response::builder().status(status).body(()).unwrap();
                        let mut send = respond.send_response(response, false).unwrap();
                        let reply = if dead { br#"{"reason":"Unregistered"}"#.to_vec() } else { Vec::new() };
                        let _ = send.send_data(reply.into(), true);
                    });
                }
            });
        }
    });
    (port, rx)
}

fn push_key_pem() -> String {
    use base64::Engine as _;
    use ring::signature::{EcdsaKeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
    let rng = ring::rand::SystemRandom::new();
    let der = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        base64::engine::general_purpose::STANDARD.encode(der.as_ref())
    )
}

/// The pane leaf with id `pane` anywhere in a `status` reply.
fn leaf_json(value: &serde_json::Value, pane: &str) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) if map.get("node").is_some_and(|n| n == "pane") && map.get("id").is_some_and(|i| i == pane) => value.clone(),
        serde_json::Value::Object(map) => map.values().map(|v| leaf_json(v, pane)).find(|v| !v.is_null()).unwrap_or_default(),
        serde_json::Value::Array(items) => items.iter().map(|v| leaf_json(v, pane)).find(|v| !v.is_null()).unwrap_or_default(),
        _ => serde_json::Value::Null,
    }
}

async fn next_push(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Pushed>) -> Pushed {
    tokio::time::timeout(common::HANG, rx.recv())
        .await
        .expect("a push")
        .expect("the fake push service is running")
}

#[tokio::test]
async fn a_phone_with_a_token_is_pushed_when_an_agent_needs_the_person() {
    let dir = Scratch(std::env::temp_dir().join(format!("wheeld-push-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(dir.0.join("AuthKey_TESTKEY123.p8"), push_key_pem()).unwrap();
    let (apns, mut pushes) = fake_apns().await;
    let (local, remote) = (free_port(), free_port());
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!(
            "[remote]\nlisten = \"127.0.0.1:{remote}\"\n\n[agent.claude]\ncommand = \"{fake}\"\n\n[push]\nafter_seconds = \"1\"\n\n[push.apns]\nkey = \"{key}\"\nkey_id = \"TESTKEY123\"\nteam_id = \"TEAM123456\"\ntopic = \"com.example.phone\"\nserver = \"http://127.0.0.1:{apns}\"\n",
            fake = env!("CARGO_BIN_EXE_wheel-fake-agent"),
            key = dir.0.join("AuthKey_TESTKEY123.p8").display(),
        ),
    )
    .unwrap();
    let _daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let token = token.trim();
    let fingerprint = remote_info(local, token).await["fingerprint"]
        .as_str()
        .unwrap()
        .to_string();
    let (mut cli, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{local}/ws?token={token}"))
            .await
            .unwrap();

    // A phone that never registered a token cannot be pushed to, and the test says so.
    let refused = local_req(&mut cli, serde_json::json!({"op":"push_test","req":1,"event":"needs_you"})).await;
    assert!(
        refused["message"].as_str().unwrap().contains("no phone has registered a push token"),
        "{refused}"
    );
    let bad = local_req(&mut cli, serde_json::json!({"op":"push_test","req":2,"event":"lunch"})).await;
    assert!(bad["message"].as_str().unwrap().contains("not a push event"), "{bad}");

    // Only a paired phone keeps a token.
    let local_register = local_req(&mut cli, serde_json::json!({"op":"push_register","req":3,"token":"abcd"})).await;
    assert_eq!(local_register["ev"], "error", "{local_register}");
    let issued = local_call(local, token, r#"{"op":"pairing_issue","req":1}"#, "pairing").await;
    let pairing = issued["token"].as_str().unwrap();
    let mut phone = remote_ws(remote, &fingerprint, &format!("pair={pairing}&name=Test%20phone"))
        .await
        .unwrap();
    next_event(&mut phone, "paired").await.unwrap();
    phone
        .send(Message::text(r#"{"op":"push_register","req":7,"token":"not hex!"}"#))
        .await
        .unwrap();
    assert_eq!(next_event(&mut phone, "error").await.unwrap()["req"], 7);
    phone
        .send(Message::text(r#"{"op":"push_register","req":8,"token":"AB12cd34"}"#))
        .await
        .unwrap();
    assert_eq!(next_event(&mut phone, "ok").await.unwrap()["req"], 8);

    // The test notification reaches Apple's service signed, with the pane a tap opens.
    let space = local_req(
        &mut cli,
        serde_json::json!({"op":"space_create","req":4,"cwd":project.to_str().unwrap()}),
    )
    .await;
    assert_eq!(space["ev"], "created", "{space}");
    let sent = local_req(&mut cli, serde_json::json!({"op":"push_test","req":5,"event":"needs_you"})).await;
    assert_eq!(sent["ev"], "ok", "{sent}");
    let push = next_push(&mut pushes).await;
    assert_eq!(push.path, "/3/device/ab12cd34");
    assert!(push.headers["authorization"].starts_with("bearer ey"), "{:?}", push.headers);
    assert_eq!(push.headers["apns-topic"], "com.example.phone");
    assert_eq!(push.headers["apns-push-type"], "alert");
    assert_eq!(push.body["event"], "needs_you");
    assert!(push.body["pane"].as_str().is_some_and(|p| p.starts_with('p')), "{}", push.body);

    // An agent waiting on a permission pushes the request's own words, once.
    let status = local_req(&mut cli, serde_json::json!({"op":"status","req":6})).await;
    // The push names this wheeld, so the same pane id on another server stays its own notification.
    let server = status["host"]["id"].as_str().unwrap().to_string();
    assert!(!server.is_empty(), "{status}");
    assert_eq!(push.body["server"], server.as_str(), "{}", push.body);
    assert_eq!(push.body["aps"]["thread-id"], format!("{server}-{}", push.body["space"].as_str().unwrap()));
    assert_eq!(push.headers["apns-collapse-id"], format!("{server}-{}-needs_you", push.body["pane"].as_str().unwrap()));
    let status: wheel_proto::ServerMsg = serde_json::from_value(status).unwrap();
    let wheel_proto::ServerMsg::Status { spaces, .. } = status else { panic!("expected status") };
    let pane = wheeld::spaces::first_pane(&spaces[0].root).to_string();

    // A quiet pane's agent waits on the person and sends nothing: the next push is the loud pane's.
    let split = local_req(&mut cli, serde_json::json!({"op":"pane_split","req":20,"pane":pane,"dir":"right"})).await;
    assert_eq!(split["ev"], "created", "{split}");
    let quiet = split["id"].as_str().unwrap().to_string();
    let muted = local_req(&mut cli, serde_json::json!({"op":"pane_push","req":21,"pane":quiet,"on":false})).await;
    assert_eq!(muted["ev"], "ok", "{muted}");
    let held = local_req(&mut cli, serde_json::json!({"op":"status","req":22})).await;
    assert_eq!(leaf_json(&held, &quiet)["quiet"], true, "the layout keeps the pane quiet: {held}");
    let started = local_req(&mut cli, serde_json::json!({"op":"pane_start","req":23,"pane":quiet,"kind":"agent"})).await;
    let quiet_agent = started["agent"].as_str().unwrap_or_else(|| panic!("pane_start reply: {started}")).to_string();
    let queued = local_req(
        &mut cli,
        serde_json::json!({"op":"agent_send","req":24,"agent":quiet_agent,"text":"needs permission"}),
    )
    .await;
    assert_eq!(queued["ev"], "agent_queued", "{queued}");
    let mut waits = false;
    for _ in common::until_hung() {
        let held = local_req(&mut cli, serde_json::json!({"op":"status","req":25})).await;
        if leaf_json(&held, &quiet)["status"]["kind"] == "needs_you" {
            waits = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(waits, "the quiet pane's agent waits on the person");

    let started = local_req(
        &mut cli,
        serde_json::json!({"op":"pane_start","req":9,"pane":pane,"kind":"agent"}),
    )
    .await;
    assert_eq!(started["ev"], "started", "{started}");
    let agent = started["agent"].as_str().unwrap_or_else(|| panic!("pane_start reply: {started}")).to_string();
    let queued = local_req(
        &mut cli,
        serde_json::json!({"op":"agent_send","req":10,"agent":agent,"text":"needs permission"}),
    )
    .await;
    assert_eq!(queued["ev"], "agent_queued", "{queued}");
    let waiting = next_push(&mut pushes).await;
    assert_eq!(waiting.body["event"], "needs_you");
    assert_eq!(waiting.body["pane"], pane.as_str());
    assert_eq!(waiting.body["aps"]["alert"]["body"], "rm -rf build");
    assert!(
        waiting.body["aps"]["alert"]["title"].as_str().unwrap().ends_with("needs you"),
        "{}",
        waiting.body
    );

    // A token Apple calls unregistered is forgotten: the next test finds no phone.
    phone
        .send(Message::text(r#"{"op":"push_register","req":11,"token":"dead01"}"#))
        .await
        .unwrap();
    next_event(&mut phone, "ok").await.unwrap();
    let dead = local_req(&mut cli, serde_json::json!({"op":"push_test","req":12,"event":"failed"})).await;
    assert!(dead["message"].as_str().unwrap().contains("Unregistered"), "{dead}");
    let gone = local_req(&mut cli, serde_json::json!({"op":"push_test","req":13,"event":"failed"})).await;
    assert!(gone["message"].as_str().unwrap().contains("no phone has registered"), "{gone}");
}

#[tokio::test]
async fn a_sessions_live_activity_starts_with_a_waiting_agent_takes_its_answer_and_ends_idle() {
    let dir = Scratch(std::env::temp_dir().join(format!("wheeld-activity-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(dir.0.join("AuthKey_TESTKEY123.p8"), push_key_pem()).unwrap();
    let (apns, mut pushes) = fake_apns().await;
    let (local, remote) = (free_port(), free_port());
    // No notification events, so every push the fake service sees is the Live Activity's.
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!(
            "[remote]\nlisten = \"127.0.0.1:{remote}\"\n\n[agent.claude]\ncommand = \"{fake}\"\n\n[push]\nevents = \"\"\n\n[push.apns]\nkey = \"{key}\"\nkey_id = \"TESTKEY123\"\nteam_id = \"TEAM123456\"\ntopic = \"com.example.phone\"\nserver = \"http://127.0.0.1:{apns}\"\n",
            fake = env!("CARGO_BIN_EXE_wheel-fake-agent"),
            key = dir.0.join("AuthKey_TESTKEY123.p8").display(),
        ),
    )
    .unwrap();
    let _daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let token = token.trim();
    let fingerprint = remote_info(local, token).await["fingerprint"].as_str().unwrap().to_string();
    let (mut cli, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{local}/ws?token={token}"))
        .await
        .unwrap();
    let local_register = local_req(&mut cli, serde_json::json!({"op":"activity_register","req":1,"token":"abcd"})).await;
    assert_eq!(local_register["ev"], "error", "only a paired phone keeps a token: {local_register}");
    let issued = local_call(local, token, r#"{"op":"pairing_issue","req":1}"#, "pairing").await;
    let pairing = issued["token"].as_str().unwrap();
    let mut phone = remote_ws(remote, &fingerprint, &format!("pair={pairing}&name=Test%20phone")).await.unwrap();
    next_event(&mut phone, "paired").await.unwrap();

    let space = local_req(&mut cli, serde_json::json!({"op":"space_create","req":2,"cwd":project.to_str().unwrap()})).await;
    assert_eq!(space["ev"], "created", "{space}");
    let status = local_req(&mut cli, serde_json::json!({"op":"status","req":3})).await;
    let server = status["host"]["id"].as_str().unwrap().to_string();
    let status: wheel_proto::ServerMsg = serde_json::from_value(status).unwrap();
    let wheel_proto::ServerMsg::Status { spaces, .. } = status else { panic!("expected status") };
    let pane = wheeld::spaces::first_pane(&spaces[0].root).to_string();
    let started = local_req(&mut cli, serde_json::json!({"op":"pane_start","req":4,"pane":pane,"kind":"agent"})).await;
    let agent = started["agent"].as_str().unwrap_or_else(|| panic!("pane_start reply: {started}")).to_string();
    let queued = local_req(&mut cli, serde_json::json!({"op":"agent_send","req":5,"agent":agent,"text":"needs permission"})).await;
    assert_eq!(queued["ev"], "agent_queued", "{queued}");
    let mut waits = false;
    for _ in common::until_hung() {
        let held = local_req(&mut cli, serde_json::json!({"op":"status","req":6})).await;
        if leaf_json(&held, &pane)["status"]["kind"] == "needs_you" {
            waits = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(waits, "the agent waits on the person");

    // The push-to-start token starts the session's activity with the request in it, lighting the screen.
    phone.send(Message::text(r#"{"op":"activity_register","req":7,"token":"5A5A"}"#)).await.unwrap();
    assert_eq!(next_event(&mut phone, "ok").await.unwrap()["req"], 7);
    let start = next_push(&mut pushes).await;
    assert_eq!(start.path, "/3/device/5a5a");
    assert_eq!(start.headers["apns-topic"], "com.example.phone.push-type.liveactivity");
    assert_eq!(start.headers["apns-push-type"], "liveactivity");
    assert_eq!(start.headers["apns-priority"], "10");
    let aps = &start.body["aps"];
    assert_eq!(aps["event"], "start", "{}", start.body);
    assert_eq!(aps["attributes-type"], "WheelActivityAttributes");
    assert_eq!(aps["attributes"]["server"], server.as_str());
    let session = aps["attributes"]["session"].as_str().unwrap().to_string();
    let content = &aps["content-state"];
    assert_eq!(content["agents"][0]["pane"], pane.as_str(), "{content}");
    assert_eq!(content["agents"][0]["state"], "needs_you");
    assert_eq!(content["agents"][0]["harness"], "claude");
    assert_eq!(content["permission"]["title"], "rm -rf build");
    assert_eq!(content["permission"]["answerable"], true);
    assert!(aps["alert"]["title"].as_str().unwrap().ends_with("needs you"), "{aps}");
    let perm = content["permission"]["id"].as_str().unwrap().to_string();

    // The activity's own token arrives; Allow, sent as the island sends it, resolves the request,
    // and the session's last agent going idle ends the activity through that token.
    phone
        .send(Message::text(serde_json::json!({"op":"activity_register","req":8,"token":"6b6b","session":session}).to_string()))
        .await
        .unwrap();
    assert_eq!(next_event(&mut phone, "ok").await.unwrap()["req"], 8);
    phone
        .send(Message::text(serde_json::json!({"op":"perm_answer","req":9,"id":perm,"choice":"allow"}).to_string()))
        .await
        .unwrap();
    assert_eq!(next_event(&mut phone, "ok").await.unwrap()["req"], 9);
    let held = local_req(&mut cli, serde_json::json!({"op":"status","req":10})).await;
    assert!(held["perms"].as_array().is_some_and(|p| p.is_empty()), "the request is gone: {}", held["perms"]);
    let end = loop {
        let push = next_push(&mut pushes).await;
        assert_eq!(push.path, "/3/device/6b6b", "{}", push.body);
        assert!(push.body["aps"]["content-state"].get("permission").is_none(), "{}", push.body);
        if push.body["aps"]["event"] == "end" {
            break push;
        }
        assert_eq!(push.body["aps"]["event"], "update", "{}", push.body);
    };
    assert!(end.body["aps"]["dismissal-date"].as_u64().is_some(), "{}", end.body);

    // A new turn starts a new activity through the push-to-start token: the ended one's token is gone.
    let again = local_req(&mut cli, serde_json::json!({"op":"agent_send","req":11,"agent":agent,"text":"needs permission"})).await;
    assert_eq!(again["ev"], "agent_queued", "{again}");
    let restart = next_push(&mut pushes).await;
    assert_eq!((restart.path.as_str(), &restart.body["aps"]["event"]), ("/3/device/5a5a", &serde_json::json!("start")));
}

/// A GET over the remote listener's pinned TLS, with `token` as a bearer when given: the status
/// line, the headers lowercased, and the body.
async fn remote_get(
    port: u16,
    fingerprint: &str,
    path: &str,
    token: Option<&str>,
) -> (String, String, String) {
    remote_get_with(port, fingerprint, path, token, "").await
}

/// `remote_get` with `extra`, whole header lines each ending in CRLF, added to the request.
async fn remote_get_with(
    port: u16,
    fingerprint: &str,
    path: &str,
    token: Option<&str>,
    extra: &str,
) -> (String, String, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let config = wheel_proto::tls::pinned(fingerprint).unwrap();
    let tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut tls = TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .unwrap();
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let request =
        format!("GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\n{auth}{extra}Connection: close\r\n\r\n");
    tls.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    let _ = tls.read_to_end(&mut raw).await;
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let (status, headers) = head.split_once("\r\n").unwrap_or((head, ""));
    (status.to_string(), headers.to_lowercase(), body.to_string())
}

/// A program on this machine's loopback that answers `/page` with a body naming the path, the
/// `Origin` and the `Host` it saw, and `/away` and `/far` with redirects written as a path and as its own loopback address. The
/// counter holds how many requests reached it.
async fn loopback_program() -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = hits.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                let line = text.lines().next().unwrap_or_default().to_string();
                let path = line.split(' ').nth(1).unwrap_or("/").to_string();
                let authorized = text.to_lowercase().contains("authorization:");
                let origin = text
                    .lines()
                    .find_map(|l| l.to_lowercase().starts_with("origin:").then(|| l[7..].trim().to_string()))
                    .unwrap_or_else(|| "none".into());
                let host = text
                    .lines()
                    .find_map(|l| l.to_lowercase().starts_with("host:").then(|| l[5..].trim().to_string()))
                    .unwrap_or_else(|| "none".into());
                let reply = match path.as_str() {
                    "/away" => "HTTP/1.1 302 Found\r\nLocation: /page\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                    "/far" => format!("HTTP/1.1 302 Found\r\nLocation: http://localhost:{port}/page?x=1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                    _ => {
                        let body = format!("saw {path} authorization={authorized} origin={origin} host={host}");
                        format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                    }
                };
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    (port, hits)
}

#[tokio::test]
async fn a_phone_reaches_the_macs_loopback_pages_through_wheeld() {
    let dir = Scratch(std::env::temp_dir().join(format!("wheeld-loopback-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let (local, remote) = (free_port(), free_port());
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!("[remote]\nlisten = \"127.0.0.1:{remote}\"\n"),
    )
    .unwrap();
    let _daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let token = token.trim();
    let fingerprint = remote_info(local, token).await["fingerprint"]
        .as_str()
        .unwrap()
        .to_string();
    let issued = local_call(local, token, r#"{"op":"pairing_issue","req":1}"#, "pairing").await;
    let pairing = issued["token"].as_str().unwrap();
    let mut phone = remote_ws(remote, &fingerprint, &format!("pair={pairing}&name=Phone"))
        .await
        .unwrap();
    let credential = next_event(&mut phone, "paired").await.unwrap()["credential"]
        .as_str()
        .unwrap()
        .to_string();
    let (program, hits) = loopback_program().await;
    let hit_count = || hits.load(std::sync::atomic::Ordering::SeqCst);

    // No browser pane is on the program's port yet: refused, and nothing reaches it.
    let (status, _, body) = remote_get(
        remote,
        &fingerprint,
        &format!("/loopback/{program}/page"),
        Some(&credential),
    )
    .await;
    assert!(status.contains(" 403 "), "{status} {body}");
    assert_eq!(body, format!("no browser pane is on localhost:{program}"));
    assert_eq!(hit_count(), 0);

    // A browser pane goes to the program's page.
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let (mut cli, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{local}/ws?token={token}"))
            .await
            .unwrap();
    let space = local_req(
        &mut cli,
        serde_json::json!({"op":"space_create","req":1,"cwd":project.to_str().unwrap()}),
    )
    .await;
    assert_eq!(space["ev"], "created", "{space}");
    let status = local_req(&mut cli, serde_json::json!({"op":"status","req":2})).await;
    let status: wheel_proto::ServerMsg = serde_json::from_value(status).unwrap();
    let wheel_proto::ServerMsg::Status { spaces, .. } = status else {
        panic!("expected status");
    };
    let pane = wheeld::spaces::first_pane(&spaces[0].root).to_string();
    let set = local_req(
        &mut cli,
        serde_json::json!({"op":"pane_set_kind","req":3,"pane":pane,"kind":"browser","url":format!("http://localhost:{program}/")}),
    )
    .await;
    assert_eq!(set["ev"], "ok", "{set}");

    // A port written with a leading zero is not the pane's port.
    let (status, _, _) = remote_get(
        remote,
        &fingerprint,
        &format!("/loopback/0{program}/page"),
        Some(&credential),
    )
    .await;
    assert!(status.contains(" 404 "), "{status}");
    assert_eq!(hit_count(), 0);

    // The program's page, at the path it would serve without the prefix, with the token kept from it.
    let (status, _, body) = remote_get(
        remote,
        &fingerprint,
        &format!("/loopback/{program}/page?q=1"),
        Some(&credential),
    )
    .await;
    assert!(status.contains(" 200 "), "{status} {body}");
    assert_eq!(body, format!("saw /page?q=1 authorization=false origin=none host=127.0.0.1:{program}"));

    // The page's origin, as the Mac names it, reaches the program as its Origin, and the host the
    // page named as its Host. An origin that is not on the loopback, one on a port no browser pane
    // is on, a host that is not the loopback, and two copies of either are refused before the
    // program sees them.
    let (status, _, body) = remote_get_with(
        remote,
        &fingerprint,
        &format!("/loopback/{program}/page"),
        Some(&credential),
        &format!("Wheel-Page-Origin: http://localhost:{program}\r\nWheel-Page-Host: localhost\r\n"),
    )
    .await;
    assert!(status.contains(" 200 "), "{status} {body}");
    assert_eq!(
        body,
        format!("saw /page authorization=false origin=http://localhost:{program} host=localhost:{program}")
    );
    for (extra, refused) in [
        ("Wheel-Page-Origin: https://evil.test\r\n".to_string(), " 400 "),
        ("Wheel-Page-Origin: http://localhost:1\r\n".to_string(), " 403 "),
        ("Wheel-Page-Host: evil.test\r\n".to_string(), " 400 "),
        (
            format!("Wheel-Page-Origin: http://localhost:{program}\r\nWheel-Page-Origin: http://localhost:{program}\r\n"),
            " 400 ",
        ),
        ("Wheel-Page-Host: localhost\r\nWheel-Page-Host: 127.0.0.1\r\n".to_string(), " 400 "),
    ] {
        let (status, _, body) = remote_get_with(
            remote,
            &fingerprint,
            &format!("/loopback/{program}/page"),
            Some(&credential),
            &extra,
        )
        .await;
        assert!(status.contains(refused), "{extra:?}: {status} {body}");
    }

    // Its redirects, as a path and as its own loopback address, stay under the prefix.
    let (status, headers, _) = remote_get(
        remote,
        &fingerprint,
        &format!("/loopback/{program}/away"),
        Some(&credential),
    )
    .await;
    assert!(status.contains(" 302 "), "{status}");
    assert!(
        headers.contains(&format!("location: /loopback/{program}/page\r\n"))
            || headers.ends_with(&format!("location: /loopback/{program}/page")),
        "{headers}"
    );
    let (_, headers, _) = remote_get(
        remote,
        &fingerprint,
        &format!("/loopback/{program}/far"),
        Some(&credential),
    )
    .await;
    assert!(
        headers.contains(&format!("location: /loopback/{program}/page?x=1\r\n"))
            || headers.ends_with(&format!("location: /loopback/{program}/page?x=1")),
        "{headers}"
    );
    let reached = hit_count();
    assert_eq!(reached, 4);

    // No token, a wrong one, or the Mac's own local token on the remote listener: refused, and
    // nothing reaches the program.
    let (status, _, _) =
        remote_get(remote, &fingerprint, &format!("/loopback/{program}/page"), None).await;
    assert!(status.contains(" 401 "), "{status}");
    let (status, _, _) = remote_get(
        remote,
        &fingerprint,
        &format!("/loopback/{program}/page"),
        Some("not-a-credential"),
    )
    .await;
    assert!(status.contains(" 401 "), "{status}");
    let (status, _, _) = remote_get(
        remote,
        &fingerprint,
        &format!("/loopback/{program}/page"),
        Some(token),
    )
    .await;
    assert!(status.contains(" 401 "), "{status}");
    assert_eq!(hit_count(), reached);

    // A pane's port nothing listens on says so, naming the port.
    let closed = free_port();
    let set = local_req(
        &mut cli,
        serde_json::json!({"op":"pane_set_kind","req":4,"pane":pane,"kind":"browser","url":format!("http://127.0.0.1:{closed}/")}),
    )
    .await;
    assert_eq!(set["ev"], "ok", "{set}");
    let (status, _, body) = remote_get(
        remote,
        &fingerprint,
        &format!("/loopback/{closed}/"),
        Some(&credential),
    )
    .await;
    assert!(status.contains(" 502 "), "{status}");
    assert!(body.contains(&format!("localhost:{closed} on the Mac")), "{body}");
}

/// One `GET` over its own pinned TLS connection, as the phone's `PinnedHTTP` sends it: the status
/// line and the body's length, or why the connection failed.
async fn remote_fetch(port: u16, fingerprint: &str, path: &str, token: &str) -> Result<(String, usize), String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let config = wheel_proto::tls::pinned(fingerprint).map_err(|e| e.to_string())?;
    let tcp = TcpStream::connect(("127.0.0.1", port)).await.map_err(|e| e.to_string())?;
    let mut tls = TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .map_err(|e| format!("handshake: {e}"))?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
    );
    tls.write_all(request.as_bytes()).await.map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    tls.read_to_end(&mut raw).await.map_err(|e| format!("read: {e}"))?;
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("no response head")?;
    let status = String::from_utf8_lossy(&raw[..end]).lines().next().unwrap_or("").to_string();
    Ok((status, raw.len() - end - 4))
}

/// The phone keeps a page for every web pane in its layout. Each page's pushed values reach it as
/// `page_data` on the phone's one connection (`page_watch`), so a phone watching twenty pages still
/// has the connections to load eight large images on one page at once.
#[tokio::test]
async fn a_phone_watching_many_pages_still_loads_every_image() {
    let dir = Scratch(std::env::temp_dir().join(format!("wheeld-streams-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let site = dir.0.join("site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.html"), "<p>post</p>").unwrap();
    let (local, remote) = (free_port(), free_port());
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!(
            "[remote]\nlisten = \"127.0.0.1:{remote}\"\n\n[artifacts.site]\npath = {:?}\n",
            site.display().to_string()
        ),
    )
    .unwrap();
    let _daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let token = token.trim();
    let fingerprint = remote_info(local, token).await["fingerprint"].as_str().unwrap().to_string();

    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let (mut cli, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{local}/ws?token={token}"))
        .await
        .unwrap();
    let space = local_req(&mut cli, serde_json::json!({"op":"space_create","req":1,"cwd":project.to_str().unwrap()})).await;
    assert_eq!(space["ev"], "created", "{space}");
    let status = local_req(&mut cli, serde_json::json!({"op":"status","req":2})).await;
    let status: wheel_proto::ServerMsg = serde_json::from_value(status).unwrap();
    let wheel_proto::ServerMsg::Status { spaces, .. } = status else { panic!("expected status") };
    let pane = wheeld::spaces::first_pane(&spaces[0].root).to_string();
    let set = local_req(
        &mut cli,
        serde_json::json!({"op":"pane_set_kind","req":3,"pane":pane,"kind":"web","artifact":"site","scope":"machine"}),
    )
    .await;
    assert_eq!(set["ev"], "ok", "{set}");
    let mut panes = vec![pane.clone()];
    for req in 0..19 {
        let split = local_req(&mut cli, serde_json::json!({"op":"pane_split","req":100 + req,"pane":pane,"dir":"right"})).await;
        assert_eq!(split["ev"], "created", "{split}");
        let id = split["id"].as_str().unwrap().to_string();
        let set = local_req(
            &mut cli,
            serde_json::json!({"op":"pane_set_kind","req":200 + req,"pane":id,"kind":"web","artifact":"site","scope":"machine"}),
        )
        .await;
        assert_eq!(set["ev"], "ok", "{set}");
        panes.push(id);
    }
    // A value pushed before the page is watched is the first one the watch sends.
    let pushed = local_req(&mut cli, serde_json::json!({"op":"artifact_data","req":4,"pane":pane,"value":{"n":1}})).await;
    assert_eq!(pushed["ev"], "ok", "{pushed}");
    // Eight images of 700 KB in the pane's data folder, as the post's were.
    let data = dir.0.join("panes").join(&pane);
    let image = vec![0x5Au8; 700 << 10];
    for i in 0..8 {
        std::fs::write(data.join(format!("img{i}.png")), &image).unwrap();
    }

    let issued = local_call(local, token, r#"{"op":"pairing_issue","req":1}"#, "pairing").await;
    let pairing = issued["token"].as_str().unwrap();
    let mut phone = remote_ws(remote, &fingerprint, &format!("pair={pairing}&name=Phone")).await.unwrap();
    let credential = next_event(&mut phone, "paired").await.unwrap()["credential"].as_str().unwrap().to_string();

    // Twenty pages watched, all on the phone's one connection.
    for (req, watched) in panes.iter().enumerate() {
        phone
            .send(Message::text(serde_json::json!({"op":"page_watch","req":req + 1,"pane":watched}).to_string()))
            .await
            .unwrap();
    }
    let first = next_event(&mut phone, "page_data").await.unwrap();
    assert_eq!(first["pane"], pane.as_str(), "{first}");
    assert_eq!(first["data"], r#"{"n":1}"#, "{first}");
    let pushed = local_req(&mut cli, serde_json::json!({"op":"artifact_data","req":5,"pane":pane,"value":{"n":2}})).await;
    assert_eq!(pushed["ev"], "ok", "{pushed}");
    let next = next_event(&mut phone, "page_data").await.unwrap();
    assert_eq!(next["data"], r#"{"n":2}"#, "{next}");
    // A page no longer watched is sent nothing.
    phone
        .send(Message::text(serde_json::json!({"op":"page_unwatch","req":50,"pane":pane}).to_string()))
        .await
        .unwrap();
    let unwatched = loop {
        let reply = next_event(&mut phone, "ok").await.unwrap();
        if reply["req"] == 50 {
            break reply;
        }
    };
    assert_eq!(unwatched["req"], 50);
    let pushed = local_req(&mut cli, serde_json::json!({"op":"artifact_data","req":6,"pane":pane,"value":{"n":3}})).await;
    assert_eq!(pushed["ev"], "ok", "{pushed}");
    let quiet = tokio::time::timeout(Duration::from_millis(300), next_event(&mut phone, "page_data")).await;
    assert!(quiet.is_err(), "an unwatched page was sent {quiet:?}");

    let fetches: Vec<_> = (0..8)
        .map(|i| {
            let (fingerprint, credential, pane) = (fingerprint.clone(), credential.clone(), pane.clone());
            tokio::spawn(async move {
                remote_fetch(remote, &fingerprint, &format!("/artifacts/{pane}/data/img{i}.png"), &credential).await
            })
        })
        .collect();
    let mut failed = Vec::new();
    for (i, fetch) in fetches.into_iter().enumerate() {
        let result = fetch.await.unwrap();
        if !matches!(&result, Ok((status, len)) if status.contains(" 200 ") && *len == 700 << 10) {
            failed.push((i, result));
        }
    }
    assert!(failed.is_empty(), "{} of 8 images failed: {failed:?}", failed.len());
}

/// A PUT of `body` over the remote listener's pinned TLS with `token` as a bearer: the status line.
async fn remote_put(port: u16, fingerprint: &str, path: &str, token: &str, body: &[u8]) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let config = wheel_proto::tls::pinned(fingerprint).unwrap();
    let tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut tls = TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .unwrap();
    let head = format!(
        "PUT {path} HTTP/1.1\r\nHost: localhost:{port}\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    tls.write_all(head.as_bytes()).await.unwrap();
    tls.write_all(body).await.unwrap();
    let mut raw = Vec::new();
    let _ = tls.read_to_end(&mut raw).await;
    let raw = String::from_utf8_lossy(&raw).into_owned();
    raw.split("\r\n").next().unwrap_or_default().to_string()
}

#[tokio::test]
async fn a_paired_mac_draws_mac_shots_and_only_a_phone_offer_counts_as_a_phone() {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot really an image, but it starts like one";
    let dir = Scratch(std::env::temp_dir().join(format!("wheeld-remote-mac-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let (local, remote) = (free_port(), free_port());
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!("[remote]\nlisten = \"127.0.0.1:{remote}\"\n"),
    )
    .unwrap();
    let _daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let token = token.trim();
    let fingerprint = remote_info(local, token).await["fingerprint"]
        .as_str()
        .unwrap()
        .to_string();
    let (mut cli, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{local}/ws?token={token}"))
            .await
            .unwrap();
    let space = local_req(
        &mut cli,
        serde_json::json!({"op":"space_create","req":1,"cwd":project.to_str().unwrap()}),
    )
    .await;
    assert_eq!(space["ev"], "created", "{space}");
    let status = local_req(&mut cli, serde_json::json!({"op":"status","req":2})).await;
    let status: wheel_proto::ServerMsg = serde_json::from_value(status).unwrap();
    let wheel_proto::ServerMsg::Status { spaces, .. } = status else {
        panic!("expected status");
    };
    let pane = wheeld::spaces::first_pane(&spaces[0].root).to_string();
    let set = local_req(
        &mut cli,
        serde_json::json!({"op":"pane_set_kind","req":3,"pane":pane,"kind":"browser","url":"https://example.test/"}),
    )
    .await;
    assert_eq!(set["ev"], "ok", "{set}");

    let pair = |name: &'static str| {
        let fingerprint = fingerprint.clone();
        async move {
            let issued = local_call(local, token, r#"{"op":"pairing_issue","req":1}"#, "pairing").await;
            let pairing = issued["token"].as_str().unwrap().to_string();
            let mut ws = remote_ws(remote, &fingerprint, &format!("pair={pairing}&name={name}"))
                .await
                .unwrap();
            let credential = next_event(&mut ws, "paired").await.unwrap()["credential"]
                .as_str()
                .unwrap()
                .to_string();
            (ws, credential)
        }
    };
    let shot = |req: u64, path: &std::path::Path, on: Option<&str>| {
        let mut frame = serde_json::json!({"op":"pane_shot","req":req,"pane":pane,"path":path.to_str().unwrap()});
        if let Some(on) = on {
            frame["on"] = on.into();
        }
        frame
    };
    // Answer the next `render_pane` with a PNG over HTTP, as the client's credential.
    async fn draw(ws: &mut Remote, port: u16, fingerprint: &str, credential: &str) {
        let asked = next_event(ws, "render_pane").await.unwrap();
        let target = wheel_proto::render_target(asked["id"].as_u64().unwrap(), None);
        let put = remote_put(port, fingerprint, &target, credential, PNG).await;
        assert!(put.contains(" 2"), "PUT {target}: {put}");
    }

    // The Mac app attached to this wheeld remotely: a paired device that offers as the Mac.
    let (mut mac, mac_credential) = pair("Remote%20Mac").await;
    offer_render(&mut mac, "mac").await;

    // A plain shot is the Mac's, so the remote Mac draws it.
    let out = dir.0.join("mac.png");
    let reply = local_req_after(&mut cli, shot(10, &out, None), draw(&mut mac, remote, &fingerprint, &mac_credential)).await;
    assert_eq!(reply["ev"], "pane_shot", "{reply}");
    assert_eq!(std::fs::read(&out).unwrap(), PNG);

    // It is no phone: `--on phone` finds none, and pane info lists the Mac alone.
    let refused = local_req(&mut cli, shot(11, &dir.0.join("none.png"), Some("phone"))).await;
    assert_eq!(refused["message"], "the phone is not attached", "{refused}");
    let info = local_req_after(
        &mut cli,
        serde_json::json!({"op":"pane_info","req":12,"pane":pane}),
        async {
            let asked = next_event(&mut mac, "inspect_pane").await.unwrap();
            assert_eq!(asked["action"], "where");
            mac.send(Message::text(
                serde_json::json!({"op":"inspected","id":asked["id"],
                    "text":r#"{"url":"https://mac.example/m","title":""}"#})
                .to_string(),
            ))
            .await
            .unwrap();
        },
    )
    .await;
    let labels: Vec<&str> = info["fields"].as_array().unwrap().iter().map(|f| f["label"].as_str().unwrap()).collect();
    assert!(labels.contains(&"Mac") && !labels.iter().any(|l| l.starts_with("Phone")), "{info}");

    // Its console reports are the Mac's.
    mac.send(Message::text(
        serde_json::json!({"op":"pane_console","req":13,"pane":pane,"reset":true,
            "entries":[{"time":1,"level":"log","text":"from the remote mac"}]})
        .to_string(),
    ))
    .await
    .unwrap();
    next_event(&mut mac, "ok").await.unwrap();
    let read = local_req(&mut cli, serde_json::json!({"op":"pane_console_read","req":14,"pane":pane,"on":"mac"})).await;
    assert_eq!(read["entries"][0]["text"], "from the remote mac", "{read}");

    // A paired phone offers as the phone: it answers only `--on phone`; a plain shot stays the Mac's.
    let (mut phone, phone_credential) = pair("Test%20phone").await;
    offer_render(&mut phone, "phone").await;
    let out = dir.0.join("phone.png");
    let reply = local_req_after(&mut cli, shot(20, &out, Some("phone")), draw(&mut phone, remote, &fingerprint, &phone_credential)).await;
    assert_eq!(reply["ev"], "pane_shot", "{reply}");
    let out = dir.0.join("mac-again.png");
    let reply = local_req_after(&mut cli, shot(21, &out, None), draw(&mut mac, remote, &fingerprint, &mac_credential)).await;
    assert_eq!(reply["ev"], "pane_shot", "{reply}");
    assert!(
        tokio::time::timeout(Duration::from_millis(200), next_event(&mut phone, "render_pane")).await.is_err(),
        "the phone was asked for a Mac shot"
    );
}

/// A connection that finishes its handshake and sends no request head, or only part of one, is
/// closed within wheeld's limit for a head; a paired device's quiet socket stays open past it.
#[tokio::test]
async fn a_connection_that_sends_no_request_is_closed_and_a_paired_socket_is_not() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir = Scratch(std::env::temp_dir().join(format!("wheeld-remote-head-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let (local, remote) = (free_port(), free_port());
    std::fs::write(dir.0.join("wheel.toml"), format!("[remote]\nlisten = \"127.0.0.1:{remote}\"\n")).unwrap();
    let daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let token = token.trim();
    let fingerprint = remote_info(local, token).await["fingerprint"].as_str().unwrap().to_string();

    let pair = local_call(local, token, r#"{"op":"pairing_issue","req":1}"#, "pairing").await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let mut paired = remote_ws(remote, &fingerprint, &format!("pair={pair}&name=Quiet")).await.unwrap();
    next_event(&mut paired, "paired").await.unwrap();

    let connect = || async {
        let config = wheel_proto::tls::pinned(&fingerprint).unwrap();
        let tcp = TcpStream::connect(("127.0.0.1", remote)).await.unwrap();
        TlsConnector::from(Arc::new(config)).connect(ServerName::try_from("localhost").unwrap(), tcp).await.unwrap()
    };
    let mut silent = connect().await;
    let mut partial = connect().await;
    partial.write_all(b"GET /ws HTTP/1.1\r\nHost: localhost\r\n").await.unwrap();
    let began = Instant::now();
    let mut byte = [0u8; 1];
    // wheeld's limit is 10 s; neither may outlive it by more than the margin.
    for (name, held) in [("silent", &mut silent), ("partial head", &mut partial)] {
        let ended = tokio::time::timeout(Duration::from_secs(16), async {
            // A 408 may precede the close: read to the end.
            loop {
                match held.read(&mut byte).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        })
        .await;
        assert!(ended.is_ok(), "the {name} connection was still open after {:?}", began.elapsed());
    }
    assert!(began.elapsed() >= Duration::from_secs(8), "closed after only {:?}", began.elapsed());

    // The paired socket said nothing for the whole of that and still answers.
    paired.send(Message::text(r#"{"op":"status","req":7}"#)).await.unwrap();
    next_event(&mut paired, "status").await.unwrap();
    drop(daemon);
}

/// Revoking a device cuts a connection of its that is not the socket: here a request whose body
/// is still arriving, which no handler is watching.
#[tokio::test]
async fn revoking_a_device_ends_its_request_that_is_still_arriving() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir = Scratch(std::env::temp_dir().join(format!("wheeld-remote-cut-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let (local, remote) = (free_port(), free_port());
    std::fs::write(dir.0.join("wheel.toml"), format!("[remote]\nlisten = \"127.0.0.1:{remote}\"\n")).unwrap();
    let daemon = start(&dir.0, local);
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let token = token.trim();
    let fingerprint = remote_info(local, token).await["fingerprint"].as_str().unwrap().to_string();
    let pair = local_call(local, token, r#"{"op":"pairing_issue","req":1}"#, "pairing").await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let mut phone = remote_ws(remote, &fingerprint, &format!("pair={pair}&name=Phone")).await.unwrap();
    let paired = next_event(&mut phone, "paired").await.unwrap();
    let (device, credential) = (paired["device"].as_str().unwrap(), paired["credential"].as_str().unwrap());
    drop(phone);

    let config = wheel_proto::tls::pinned(&fingerprint).unwrap();
    let tcp = TcpStream::connect(("127.0.0.1", remote)).await.unwrap();
    let mut upload =
        TlsConnector::from(Arc::new(config)).connect(ServerName::try_from("localhost").unwrap(), tcp).await.unwrap();
    let path = dir.0.join("never-written");
    let head = format!(
        "PUT /file?path={} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {credential}\r\nContent-Length: 1000\r\n\r\npart",
        path.display()
    );
    upload.write_all(head.as_bytes()).await.unwrap();
    let mut byte = [0u8; 1];
    let early = tokio::time::timeout(Duration::from_millis(700), upload.read(&mut byte)).await;
    assert!(early.is_err(), "wheeld answered before the body arrived: {early:?}");

    local_call(local, token, &format!(r#"{{"op":"device_revoke","req":2,"id":"{device}"}}"#), "ok").await;
    // Left alone the upload is answered 408 once it has been idle: the revoke ends it first.
    let mut said = [0u8; 256];
    let n = upload.read(&mut said).await.unwrap_or(0);
    assert_eq!(n, 0, "the revoked device's upload was answered, not cut: {}", String::from_utf8_lossy(&said[..n]));
    assert!(!path.exists());
    drop(daemon);
}

/// A wheeld with a remote listener on a scratch folder, its token and its certificate's fingerprint.
struct Listening {
    dir: Scratch,
    daemon: Option<Wheeld>,
    local: u16,
    remote: u16,
    token: String,
    fingerprint: String,
}

impl Listening {
    async fn new(name: &str) -> Listening {
        let dir = Scratch(std::env::temp_dir().join(format!("wheeld-{name}-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&dir.0);
        std::fs::create_dir_all(&dir.0).unwrap();
        let (local, remote) = (free_port(), free_port());
        std::fs::write(dir.0.join("wheel.toml"), format!("[remote]\nlisten = \"127.0.0.1:{remote}\"\n")).unwrap();
        let daemon = Some(start(&dir.0, local));
        let token = std::fs::read_to_string(dir.0.join("token")).unwrap().trim().to_string();
        let fingerprint = remote_info(local, &token).await["fingerprint"].as_str().unwrap().to_string();
        Listening { dir, daemon, local, remote, token, fingerprint }
    }

    /// The pairing connection, just after its `paired` frame, and that frame.
    async fn pair(&self, name: &str) -> (Remote, serde_json::Value) {
        let token = local_call(self.local, &self.token, r#"{"op":"pairing_issue","req":1}"#, "pairing").await["token"]
            .as_str()
            .unwrap()
            .to_string();
        let mut ws = remote_ws(self.remote, &self.fingerprint, &format!("pair={token}&name={name}")).await.unwrap();
        let paired = next_event(&mut ws, "paired").await.unwrap();
        (ws, paired)
    }

    async fn device_names(&self) -> Vec<String> {
        let devices = local_call(self.local, &self.token, r#"{"op":"device_list","req":1}"#, "devices").await;
        devices["devices"].as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap().to_string()).collect()
    }

    fn saved(&self) -> Vec<serde_json::Value> {
        serde_json::from_str(&std::fs::read_to_string(self.dir.0.join("devices.json")).unwrap()).unwrap()
    }

    /// Stop wheeld, `edit` what it saved about each device, and start it again.
    fn restart_with(&mut self, edit: impl Fn(&mut serde_json::Value)) {
        self.daemon = None;
        let mut devices = self.saved();
        devices.iter_mut().for_each(edit);
        std::fs::write(self.dir.0.join("devices.json"), serde_json::to_string(&devices).unwrap()).unwrap();
        self.daemon = Some(start(&self.dir.0, self.local));
    }
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

#[tokio::test]
async fn a_credential_unused_for_30_days_is_refused_and_its_device_is_removed() {
    let mut wheeld = Listening::new("unused").await;
    let mut keys = Vec::new();
    for name in ["Stale", "Recent", "Undated"] {
        let (mut ws, paired) = wheeld.pair(name).await;
        let key = paired["credential"].as_str().unwrap().to_string();
        let _ = ws.close(None).await;
        remote_status(wheeld.remote, &wheeld.fingerprint, &key).await.expect("just paired");
        keys.push(key);
    }
    let day = 24 * 60 * 60 * 1000;
    wheeld.restart_with(|d| match d["name"].as_str().unwrap() {
        "Stale" => d["last_seen_ms"] = (unix_ms() - 31 * day).into(),
        "Recent" => d["last_seen_ms"] = (unix_ms() - 29 * day).into(),
        _ => {
            d.as_object_mut().unwrap().remove("last_seen_ms");
        }
    });
    assert_eq!(wheeld.device_names().await, ["Recent", "Undated"]);
    let status = |key: String| {
        let wheeld = &wheeld;
        async move { remote_status(wheeld.remote, &wheeld.fingerprint, &key).await }
    };
    let refused = status(keys[0].clone()).await.expect_err("31 days unused");
    assert!(refused.to_string().contains("401"), "{refused:#}");
    status(keys[1].clone()).await.expect("29 days unused");
    status(keys[2].clone()).await.expect("no recorded use");
}

#[tokio::test]
async fn a_pairing_the_device_never_presented_its_credential_for_leaves_no_device() {
    let mut wheeld = Listening::new("pending").await;
    // Lost drops with the paired frame on its way. Read takes the frame and goes on using the
    // pairing connection, which says nothing about whether it kept the credential.
    drop(wheeld.pair("Lost").await);
    let (mut ws, _) = wheeld.pair("Read").await;
    ws.send(Message::text(r#"{"op":"status","req":1}"#)).await.unwrap();
    next_event(&mut ws, "status").await.unwrap();
    let _ = ws.close(None).await;
    let (_, paired) = wheeld.pair("Kept").await;
    let kept = paired["credential"].as_str().unwrap().to_string();
    remote_status(wheeld.remote, &wheeld.fingerprint, &kept).await.expect("the received credential works");
    let pending = |name: &str| wheeld.saved().iter().find(|d| d["name"] == name).unwrap().get("pending_until_ms").is_some();
    assert!(pending("Lost") && pending("Read") && !pending("Kept"));
    wheeld.restart_with(|d| {
        if d.get("pending_until_ms").is_some() {
            d["pending_until_ms"] = (unix_ms() - 1).into();
        }
    });
    assert_eq!(wheeld.device_names().await, ["Kept"]);
    remote_status(wheeld.remote, &wheeld.fingerprint, &kept).await.expect("still works");
}

#[tokio::test]
async fn a_signed_link_works_on_the_listener_that_signed_it_and_ends_with_its_device() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let wheeld = Listening::new("link").await;
    let clip = wheeld.dir.0.join("clip.mp4");
    std::fs::write(&clip, "frames").unwrap();
    let (mut ws, paired) = wheeld.pair("Phone").await;
    let key = paired["credential"].as_str().unwrap().to_string();
    ws.send(Message::text(r#"{"op":"status","req":1}"#)).await.unwrap();
    next_event(&mut ws, "status").await.unwrap();

    // One request over the remote listener's TLS or the local one's TCP: the whole response.
    let http = |remote: bool, method: &'static str, path: String, bearer: String| {
        let wheeld = &wheeld;
        async move {
            let auth = if bearer.is_empty() { String::new() } else { format!("Authorization: Bearer {bearer}\r\n") };
            let request = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n{auth}Content-Length: 0\r\nConnection: close\r\n\r\n");
            let port = if remote { wheeld.remote } else { wheeld.local };
            let tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let mut io: Box<dyn wheel_proto::fetch::Io> = if remote {
                let config = wheel_proto::tls::pinned(&wheeld.fingerprint).unwrap();
                Box::new(TlsConnector::from(Arc::new(config)).connect(ServerName::try_from("localhost").unwrap(), tcp).await.unwrap())
            } else {
                Box::new(tcp)
            };
            io.write_all(request.as_bytes()).await.unwrap();
            let mut raw = Vec::new();
            let _ = io.read_to_end(&mut raw).await;
            String::from_utf8_lossy(&raw).into_owned()
        }
    };
    let ask = format!("/file/link?path={}&any=1", wheeld.dir.0.join("clip.mp4").display());
    let sign = |remote: bool, bearer: String| {
        let (http, ask) = (&http, ask.clone());
        async move {
            let response = http(remote, "POST", ask, bearer).await;
            assert!(response.starts_with("HTTP/1.1 200"), "{response}");
            response.split("\r\n\r\n").nth(1).unwrap().to_string()
        }
    };
    let local = sign(false, wheeld.token.clone()).await;
    let remote = sign(true, key.clone()).await;
    for (link, own) in [(&local, false), (&remote, true)] {
        let other = http(!own, "GET", link.clone(), String::new()).await;
        assert!(other.starts_with("HTTP/1.1 404"), "signed on remote={own}: {other}");
        let served = http(own, "GET", link.clone(), String::new()).await;
        assert!(served.starts_with("HTTP/1.1 200") && served.ends_with("frames"), "signed on remote={own}: {served}");
    }

    let id = wheeld.saved()[0]["id"].as_str().unwrap().to_string();
    local_call(wheeld.local, &wheeld.token, &format!(r#"{{"op":"device_revoke","req":1,"id":"{id}"}}"#), "ok").await;
    let revoked = http(true, "GET", remote, String::new()).await;
    assert!(revoked.starts_with("HTTP/1.1 404"), "{revoked}");
    assert!(http(false, "GET", local, String::new()).await.starts_with("HTTP/1.1 200"), "the machine's own link stays");
}

#[tokio::test]
async fn revoking_a_device_ends_its_link_download_in_progress() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let wheeld = Listening::new("link-cut").await;
    // Far more than the socket buffers hold, so most of it is unsent when the device is revoked.
    let size = 256 * 1024 * 1024;
    let clip = wheeld.dir.0.join("clip.mp4");
    std::fs::File::create(&clip).unwrap().set_len(size).unwrap();
    let (mut ws, paired) = wheeld.pair("Phone").await;
    let key = paired["credential"].as_str().unwrap().to_string();
    ws.send(Message::text(r#"{"op":"status","req":1}"#)).await.unwrap();
    next_event(&mut ws, "status").await.unwrap();

    let connect = || async {
        let config = wheel_proto::tls::pinned(&wheeld.fingerprint).unwrap();
        let tcp = TcpStream::connect(("127.0.0.1", wheeld.remote)).await.unwrap();
        TlsConnector::from(Arc::new(config)).connect(ServerName::try_from("localhost").unwrap(), tcp).await.unwrap()
    };
    let mut sign = connect().await;
    let request = format!(
        "POST /file/link?path={}&any=1 HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {key}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        clip.display()
    );
    sign.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    let _ = sign.read_to_end(&mut raw).await;
    let link = String::from_utf8_lossy(&raw).split("\r\n\r\n").nth(1).unwrap().to_string();

    // A player's connection: it sends the link and no credential.
    let mut download = connect().await;
    let request = format!("GET {link} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    download.write_all(request.as_bytes()).await.unwrap();
    let mut first = [0u8; 1024];
    download.read_exact(&mut first).await.unwrap();
    assert!(first.starts_with(b"HTTP/1.1 200"), "{}", String::from_utf8_lossy(&first));

    let id = wheeld.saved()[0]["id"].as_str().unwrap().to_string();
    local_call(wheeld.local, &wheeld.token, &format!(r#"{{"op":"device_revoke","req":1,"id":"{id}"}}"#), "ok").await;
    let rest = tokio::time::timeout(common::HANG, async {
        let (mut got, mut chunk) = (first.len() as u64, vec![0u8; 64 * 1024]);
        while let Ok(n @ 1..) = download.read(&mut chunk).await {
            got += n as u64;
        }
        got
    })
    .await
    .expect("the revoked device's download was still open after 30 s");
    assert!(rest < size, "the whole file arrived after the revoke: {rest} bytes");
}
