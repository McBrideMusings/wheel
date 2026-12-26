//! A request with no credential is refused before its body is read: each route that takes a body
//! answers a head that promises a megabyte and sends none of it.

use crate::common;

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const TOKEN: &str = "body-after-token-test-token";

/// The status of `method target` sent with `headers`, a megabyte promised and no body byte sent;
/// `None` when wheeld waits for the body.
async fn status_with_no_body(addr: &str, method: &str, target: &str, headers: &str) -> Option<u16> {
    let mut tcp = TcpStream::connect(addr).await.unwrap();
    let head = format!(
        "{method} {target} HTTP/1.1\r\nHost: {addr}\r\n{headers}Content-Type: application/json\r\nContent-Length: 1048576\r\n\r\n"
    );
    tcp.write_all(head.as_bytes()).await.unwrap();
    let mut buf = [0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(2), tcp.read(&mut buf)).await.ok()?.unwrap();
    String::from_utf8_lossy(&buf[..n]).get(9..12)?.parse().ok()
}

#[tokio::test]
async fn a_request_with_no_token_is_refused_with_its_body_unread() {
    let dir = std::env::temp_dir().join(format!("wheel-body-after-token-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let state = wheeld::AppState::new("/dev/null".into(), TOKEN.into(), dir.clone(), env!("CARGO_BIN_EXE_wheeld").into());
    let serving = tokio::spawn(wheeld::serve(listener, state.clone()));
    let _daemon = common::Daemon::new(serving, state);

    for (method, target) in [
        ("PUT", "/render/1"),
        ("PUT", "/file?path=/tmp/x"),
        ("PUT", "/feed-picture/1"),
        ("POST", "/feed/p1/input"),
        ("PUT", "/artifacts/p1/.wheel/state/k"),
        ("POST", "/artifacts/p1/.wheel/submit"),
        ("POST", "/artifacts/p1/.wheel/run"),
        ("POST", "/artifacts/p1/.wheel/agent"),
        ("POST", "/artifacts/p1/.wheel/open"),
    ] {
        assert_eq!(status_with_no_body(&addr, method, target, "").await, Some(401), "{method} {target} with no token");
        let wrong = "Authorization: Bearer not-the-token\r\n";
        assert_eq!(status_with_no_body(&addr, method, target, wrong).await, Some(401), "{method} {target} with a wrong token");
    }
    // A browser's request is refused as one, unread too.
    let origin = format!("Origin: http://evil.example\r\nAuthorization: Bearer {TOKEN}\r\n");
    assert_eq!(status_with_no_body(&addr, "PUT", "/render/1", &origin).await, Some(403));
    let _ = std::fs::remove_dir_all(&dir);
}
