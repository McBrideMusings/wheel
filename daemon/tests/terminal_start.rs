//! A new terminal's shell runs even when a signal reaches the step before it (macOS): a signal
//! being delivered on another thread while that step execs kills the new program with SIGILL.
//! A test binary of its own, because it sets the environment every child inherits.

#![cfg(target_os = "macos")]

#[path = "it/common/mod.rs"]
mod common;

use common::{term_next, TermFrame};
use futures_util::{SinkExt as _, StreamExt as _};
use tokio_tungstenite::tungstenite::Message;
use wheel_proto::{ClientMsg, ServerMsg, TermStreamMsg};

const TOKEN: &str = "test-token";
/// A shell the signal reaches dies; a loop this long meets that many times over.
const STARTS: u64 = 60;

#[test]
fn every_new_terminal_runs_its_shell_while_signals_reach_the_step_before_it() {
    let dir = std::env::temp_dir().join(format!("wheeld-terminal-start-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let library = dir.join("sigurg.dylib");
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/terminal_start/sigurg.c");
    let built = std::process::Command::new("cc").args(["-dynamiclib", "-o"]).arg(&library).arg(source).status().unwrap();
    assert!(built.success());
    // SAFETY: the only test of this binary, before any thread of its own starts.
    unsafe {
        std::env::set_var("DYLD_INSERT_LIBRARIES", &library);
        std::env::set_var("SHELL", "/bin/sh");
        std::env::set_var("HOME", &dir);
        std::env::set_var("SIGURG_REACHED", dir.join("reached"));
    }
    let ended = tokio::runtime::Runtime::new().unwrap().block_on(exit_codes(&dir));
    let reached = dir.join("reached").exists();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(reached, "the signal library never loaded into the step before the shell");
    let died: Vec<_> = ended.iter().enumerate().filter(|(_, code)| **code != Some(0)).collect();
    assert!(died.is_empty(), "{} of {STARTS} shells did not run `exit 0`: {died:?}", died.len());
}

/// Open [`STARTS`] terminals, tell each shell to exit, and say how each ended.
async fn exit_codes(dir: &std::path::Path) -> Vec<Option<u32>> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let state = wheeld::AppState::with_machine_file("/dev/null".into(), TOKEN.into(), dir.to_path_buf(), dir.join("wheel.toml"), env!("CARGO_BIN_EXE_wheeld").into());
    tokio::spawn(wheeld::serve(listener, state));
    let mut control = tokio_tungstenite::connect_async(format!("{url}?token={TOKEN}")).await.unwrap().0;
    let mut ended = Vec::new();
    for req in 1..=STARTS {
        let open = ClientMsg::TermOpen { req: Some(req), cwd: Some("/tmp".into()), cols: 80, rows: 24 };
        control.send(Message::Text(serde_json::to_string(&open).unwrap().into())).await.unwrap();
        let id = loop {
            let Message::Text(text) = control.next().await.unwrap().unwrap() else { continue };
            match serde_json::from_str(&text).unwrap() {
                ServerMsg::TermOpened { id, .. } => break id,
                ServerMsg::Error { message, .. } => panic!("term_open failed: {message}"),
                _ => {}
            }
        };
        // A shell that has already died may be gone before anything attaches to it.
        let target = wheel_proto::term_stream_target(&id, None, false);
        let stream = wheel_proto::sibling_socket(&format!("{url}?token={TOKEN}"), &target).unwrap();
        let Ok((mut stream, _)) = tokio_tungstenite::connect_async(stream).await else {
            ended.push(None);
            continue;
        };
        let _ = stream.send(Message::binary(b"exit 0\n".to_vec())).await;
        ended.push(loop {
            match term_next(&mut stream).await {
                TermFrame::Said(TermStreamMsg::Exited { code }) => break code,
                TermFrame::Closed => break None,
                _ => {}
            }
        });
    }
    ended
}
