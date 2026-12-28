//! A terminal whose process crashes says so on its screen, a start whose process has already
//! crashed by the reply is refused with the reason, and a pane restored or reloaded into such a
//! process keeps what it saved.

use crate::common;

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use tokio_tungstenite::tungstenite::Message;
use wheel_proto::{ClientMsg, Node, PaneKind, ServerMsg};

const TOKEN: &str = "crash-test-token";
const CRASHED: &str = "wheel: this terminal's program crashed (Illegal instruction";

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Run {
    dir: PathBuf,
    url: String,
    ws: Ws,
    _daemon: common::Daemon,
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A daemon whose terminals start `shell`, `warden` naming the program the terminal helper lies
/// beside.
async fn run(name: &str, shell: &str, warden: impl FnOnce(&Path) -> PathBuf) -> Run {
    run_on(name, shell, None, warden).await
}

/// [`run`] on a daemon that restores `layout`.
async fn run_on(name: &str, shell: &str, layout: Option<serde_json::Value>, warden: impl FnOnce(&Path) -> PathBuf) -> Run {
    let dir = std::env::temp_dir().join(format!("wheel-crash-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let program = dir.join("shell");
    script(&program, shell);
    std::fs::write(dir.join("wheel.toml"), format!("[terminal]\nshell = {:?}\n", program.display().to_string())).unwrap();
    if let Some(layout) = layout {
        std::fs::write(dir.join("spaces.json"), layout.to_string()).unwrap();
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token={TOKEN}", listener.local_addr().unwrap());
    let state = wheeld::AppState::new("/dev/null".into(), TOKEN.into(), dir.clone(), warden(&dir));
    state.restore_spaces(dir.join("spaces.json")).await.unwrap();
    let serving = tokio::spawn(wheeld::serve(listener, state.clone()));
    let ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    Run { dir, url, ws, _daemon: common::Daemon::new(serving, state) }
}

impl Run {
    async fn call(&mut self, msg: ClientMsg) -> ServerMsg {
        let value = serde_json::to_value(&msg).unwrap();
        let req = value["req"].as_u64();
        self.ws.send(Message::Text(value.to_string().into())).await.unwrap();
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(60), self.ws.next()).await.expect("daemon replied");
            let Message::Text(text) = frame.unwrap().unwrap() else { continue };
            let reply: ServerMsg = serde_json::from_str(&text).unwrap();
            if reply.req() == req {
                return reply;
            }
        }
    }

    /// The first pane of a new space in this run's directory, which is empty.
    async fn space(&mut self) -> String {
        let cwd = Some(self.dir.display().to_string());
        let made = self.call(ClientMsg::SpaceCreate { req: Some(1), cwd, name: None, focus: false, pane: None, session: None }).await;
        assert!(matches!(made, ServerMsg::Created { .. }), "{made:?}");
        let ServerMsg::Status { spaces, .. } = self.call(ClientMsg::Status { req: Some(2) }).await else { panic!("no status") };
        wheeld::spaces::first_pane(&spaces[0].root).to_string()
    }

    async fn pane_run(&mut self, pane: &str, command: &str, exec: bool) -> ServerMsg {
        self.call(ClientMsg::PaneRun { req: Some(3), pane: pane.into(), command: command.into(), focus: false, site: None, exec }).await
    }

    /// The terminal of the pane `pane run` answered with, read until its screen holds `marker`.
    async fn screen_of(&mut self, made: ServerMsg, marker: &str) -> String {
        let ServerMsg::Created { id: pane, .. } = made else { panic!("expected created, got {made:?}") };
        let ServerMsg::Status { spaces, .. } = self.call(ClientMsg::Status { req: Some(4) }).await else { panic!("no status") };
        let term = term_of(&spaces[0].root, &pane).expect("a terminal pane");
        // Lets the program crash, now that the start has been answered.
        std::fs::write(self.dir.join("go"), "").unwrap();
        self.screen(&term, marker).await
    }

    /// Terminal `term`'s screen, read until it holds `marker` or the terminal closes.
    async fn screen(&self, term: &str, marker: &str) -> String {
        let mut stream = common::term_stream(&self.url, TOKEN, &wheel_proto::term_stream_target(term, None, true)).await;
        let mut text = String::new();
        let read = async {
            while !text.contains(marker) {
                match common::term_next(&mut stream).await {
                    common::TermFrame::Bytes(bytes) => text.push_str(&String::from_utf8_lossy(&bytes)),
                    common::TermFrame::Closed => break,
                    common::TermFrame::Said(_) => {}
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(60), read).await;
        text
    }
}

fn term_of(node: &Node, pane: &str) -> Option<String> {
    match node {
        Node::Pane { id, kind: PaneKind::Terminal { term, .. }, .. } if id == pane => Some(term.clone()),
        Node::Pane { .. } => None,
        Node::Split { a, b, .. } => term_of(a, pane).or_else(|| term_of(b, pane)),
    }
}

/// Waits for the test's `go` file, then crashes.
fn crashes_on_go(dir: &str) -> String {
    format!("while [ ! -e '{dir}/go' ]; do sleep 0.05; done\nkill -ILL $$\n")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_is_said_after_a_typed_command_the_terminal_echoed() {
    let mut run = run("typed", "read line\nwhile [ ! -e \"$(dirname \"$0\")/go\" ]; do sleep 0.05; done\nkill -ILL $$\n", |_| env!("CARGO_BIN_EXE_wheeld").into()).await;
    let pane = run.space().await;
    let made = run.pane_run(&pane, "echo hi", false).await;
    let text = run.screen_of(made, CRASHED).await;
    assert!(text.contains("echo hi") && text.contains(CRASHED), "{text:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_ran_without_printing_is_not_said_never_to_have_started() {
    let mut run = run("silent", "exec /bin/sh \"$@\"\n", |_| env!("CARGO_BIN_EXE_wheeld").into()).await;
    let pane = run.space().await;
    let command = crashes_on_go(&run.dir.display().to_string());
    let made = run.pane_run(&pane, &command, true).await;
    let text = run.screen_of(made, CRASHED).await;
    assert!(text.contains(CRASHED) && !text.contains("did not start"), "{text:?}");
}

/// A `warden` whose terminal helper is dead before the daemon can ask after it: a child of it
/// keeps the report pipe open until then.
#[cfg(target_os = "macos")]
fn dead_helper(dir: &Path) -> PathBuf {
    script(
        &dir.join("wheeld-tty"),
        "printf . >&3\ntrap '' HUP\n( while case $(ps -o stat= -p $$) in Z*|'') false ;; esac; do :; done ) </dev/null >/dev/null 2>&1 &\nkill -ILL $$\n",
    );
    dir.join("wheeld")
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn a_restore_or_reload_into_a_crashed_shell_keeps_what_the_pane_saved() {
    let agent = serde_json::json!({ "name": "claude", "conversation": "c-1" });
    let env = serde_json::json!({ "PICKED_FOR_THIS_PANE": "yes" });
    let layout = serde_json::json!({
        "next_id": 2,
        "spaces": [{
            "id": "s1",
            "name": "kept",
            "root": { "node": "pane", "id": "p1", "cwd": "/tmp", "kind": "terminal", "term": "t1", "agent": agent, "env": env, "command": "make dev" },
        }],
    });
    let mut run = run_on("kept", "", Some(layout), dead_helper).await;
    let kept = |dir: &Path, pane: &Node| {
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("spaces.json")).unwrap()).unwrap();
        for (from, leaf) in [("status", serde_json::to_value(pane).unwrap()), ("spaces.json", saved["spaces"][0]["root"].clone())] {
            assert_eq!(leaf["kind"], "terminal", "{from}: {leaf}");
            assert_eq!(leaf["agent"], agent, "{from}: {leaf}");
            assert_eq!(leaf["env"], env, "{from}: {leaf}");
            assert_eq!(leaf["command"], "make dev", "{from}: {leaf}");
        }
    };

    let ServerMsg::Status { spaces, .. } = run.call(ClientMsg::Status { req: Some(2) }).await else { panic!("no status") };
    kept(&run.dir, &spaces[0].root);
    let restored = term_of(&spaces[0].root, "p1").unwrap();
    assert_ne!(restored, "t1");

    let reloaded = run.call(ClientMsg::PaneReload { req: Some(8), pane: "p1".into(), set: Default::default(), unset: vec![] }).await;
    let ServerMsg::Error { message, .. } = reloaded else { panic!("a dead shell was reported as reloaded: {reloaded:?}") };
    assert!(message.contains("crashed (Illegal instruction"), "{message}");
    let ServerMsg::Status { spaces, .. } = run.call(ClientMsg::Status { req: Some(9) }).await else { panic!("no status") };
    kept(&run.dir, &spaces[0].root);
    let new = term_of(&spaces[0].root, "p1").unwrap();
    assert_ne!(new, restored);
    let screen = run.screen(&new, CRASHED).await;
    assert!(screen.contains(CRASHED), "{screen:?}");
}

/// The helper here dies before the daemon can reply: a child of it keeps the report pipe open
/// until it is dead, so the start is not answered first. macOS, where a terminal has a helper.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn a_start_whose_process_has_crashed_is_refused_with_the_reason() {
    let mut run = run("refused", "", dead_helper).await;
    let pane = run.space().await;
    let open = run.call(ClientMsg::TermOpen { req: Some(5), cwd: Some("/tmp".into()), cols: 80, rows: 24 }).await;
    let kind = run
        .call(ClientMsg::PaneSetKind { req: Some(6), pane: pane.clone(), kind: wheel_proto::NewPaneKind::Terminal, files: None, home: None, artifact: None, scope: None, url: None, plugin: None })
        .await;
    let typed = run.pane_run(&pane, "echo hi", false).await;
    let exec = run.pane_run(&pane, "echo hi", true).await;
    for reply in [open, kind, typed, exec] {
        let ServerMsg::Error { message, .. } = reply else { panic!("a dead start was reported as started: {reply:?}") };
        assert!(message.contains("crashed (Illegal instruction"), "{message}");
    }
    let ServerMsg::Status { spaces, terms, .. } = run.call(ClientMsg::Status { req: Some(7) }).await else { panic!("no status") };
    assert!(terms.is_empty(), "{terms:?}");
    assert!(matches!(spaces[0].root, Node::Pane { .. }), "a pane run left a pane behind");
}
