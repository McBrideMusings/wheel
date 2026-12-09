//! A title button's `state` command runs only for a space some client's window shows, and dies with
//! wheeld: one still running when wheeld is killed is killed by its warden rather than left
//! orphaned.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A scratch directory removed when the test ends, failed or not.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Kills wheeld when dropped, so a test that fails part-way leaves no daemon running.
struct Daemon(std::process::Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// True while `pid` is a process that has not exited (a zombie counts as exited).
fn running(pid: &str) -> bool {
    let out = Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap();
    let stat = String::from_utf8_lossy(&out.stdout);
    !stat.trim().is_empty() && !stat.trim_start().starts_with('Z')
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// The scratch directory of the test called `name`.
fn scratch(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("wheeld-title-{name}-{}", std::process::id()))
}

/// A scratch directory holding a machine file with one `[[title.button]]` whose `state` is
/// `state`, and a saved layout of one space `s1`; wheeld started on it, and a connection to it.
async fn start(name: &str, state: &str) -> (Scratch, Daemon, Ws) {
    start_in(name, state, true).await
}

/// [`start`], with the space's folder made only when `project` says so.
async fn start_in(name: &str, state: &str, project_exists: bool) -> (Scratch, Daemon, Ws) {
    let dir = Scratch(scratch(name));
    let _ = std::fs::remove_dir_all(&dir.0);
    let project = dir.0.join("project");
    std::fs::create_dir_all(if project_exists { &project } else { &dir.0 }).unwrap();
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!("[[title.button]]\nid = 'probe'\nicon = 'clock'\nstate = '{state}'\nevery = 1\n"),
    )
    .unwrap();
    let saved = serde_json::json!({
        "spaces": [{
            "id": "s1", "name": "project", "focus": "p1",
            "root": {"node": "pane", "id": "p1", "kind": "web", "scope": "machine", "name": "viewer", "cwd": project},
        }],
        "next_id": 2,
    });
    std::fs::write(dir.0.join("spaces.json"), saved.to_string()).unwrap();
    let port = free_port();
    let daemon = Daemon(
        Command::new(env!("CARGO_BIN_EXE_wheeld"))
            .args(["--listen", &format!("127.0.0.1:{port}")])
            .arg("--log-dir")
            .arg(&dir.0)
            .arg("--support-dir")
            .arg(&dir.0)
            .arg("--machine-file")
            .arg(dir.0.join("wheel.toml"))
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let log = dir.0.join("wheeld.log");
    let started = Instant::now();
    while !std::fs::read_to_string(&log).is_ok_and(|t| t.contains("spaces restored")) {
        assert!(started.elapsed() < Duration::from_secs(60), "wheeld never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let token = std::fs::read_to_string(dir.0.join("token")).unwrap();
    let url = format!("ws://127.0.0.1:{port}/ws?token={}", token.trim());
    let ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
    (dir, daemon, ws)
}

/// Report that window `w1` shows `space` (or nothing, with `None`).
async fn view(ws: &mut Ws, space: Option<&str>) {
    let frame = serde_json::json!({"op": "view", "req": 1, "window": "w1", "space": space});
    ws.send(Message::Text(frame.to_string().into())).await.unwrap();
}

/// Wait up to `limit` for `path` to hold something; its text, or `None`.
async fn written(path: &Path, limit: Duration) -> Option<String> {
    let started = Instant::now();
    while started.elapsed() < limit {
        if let Some(text) = std::fs::read_to_string(path).ok().filter(|t| !t.trim().is_empty()) {
            return Some(text);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    None
}

#[tokio::test(flavor = "multi_thread")]
async fn a_state_command_runs_only_while_a_window_shows_its_space() {
    // Inside the scratch directory `start` makes, so it goes with it.
    let marks = scratch("shown").join("marks");
    let (_dir, _daemon, mut ws) = start("shown", &format!("echo ran >> {}", marks.display())).await;

    // Three ticks with no window: nothing runs.
    assert_eq!(written(&marks, Duration::from_secs(3)).await, None, "an unshown space ran its state");

    // A window shows the space: its state runs, and runs again each `every` while shown.
    view(&mut ws, Some("s1")).await;
    assert!(written(&marks, Duration::from_secs(10)).await.is_some(), "the shown space never ran its state");
    let started = Instant::now();
    while std::fs::read_to_string(&marks).unwrap().lines().count() < 3 {
        assert!(started.elapsed() < Duration::from_secs(10), "the shown space's state did not run again on its timer");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // The window shows nothing again: at most the run already in flight lands, then nothing.
    view(&mut ws, None).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let settled = std::fs::read_to_string(&marks).unwrap().lines().count();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let after = std::fs::read_to_string(&marks).unwrap().lines().count();
    assert_eq!(after, settled, "the space kept running its state after no window showed it");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_state_command_in_flight_dies_with_wheeld() {
    let pid_file = scratch("warden").join("sleep.pid");
    // The state command backgrounds a long sleep, records its pid, and waits on it.
    let (_dir, mut daemon, mut ws) =
        start("warden", &format!("sleep 47 & echo $! > {}; wait", pid_file.display())).await;
    view(&mut ws, Some("s1")).await;
    let sleep = written(&pid_file, Duration::from_secs(60))
        .await
        .expect("the state command never ran")
        .trim()
        .to_string();
    assert!(running(&sleep));

    daemon.0.kill().unwrap();
    daemon.0.wait().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while running(&sleep) {
        if Instant::now() > deadline {
            let _ = Command::new("kill").args(["-9", &sleep]).status();
            panic!("sleep {sleep} outlived wheeld");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Whether a `title_buttons_changed` for `space` holding button `id` arrives within `limit`.
async fn changed_with(ws: &mut Ws, space: &str, id: &str, limit: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + limit;
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, ws.next()).await {
        let Message::Text(text) = frame else { continue };
        let msg: serde_json::Value = serde_json::from_str(&text).unwrap();
        if msg["ev"] == "title_buttons_changed"
            && msg["space"] == space
            && msg["buttons"].as_array().is_some_and(|b| b.iter().any(|b| b["id"] == id))
        {
            return true;
        }
    }
    false
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_project_file_reaches_clients_without_a_poll() {
    let (dir, _daemon, mut ws) = start("watch", "true").await;
    std::fs::write(
        dir.0.join("project").join("wheel.toml"),
        "[[title.button]]\nid = 'added'\nicon = 'star'\ncommand = 'true'\n",
    )
    .unwrap();
    assert!(
        changed_with(&mut ws, "s1", "added", Duration::from_secs(10)).await,
        "a button added to the project's wheel.toml never reached the client"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_folder_made_after_wheeld_started_is_watched() {
    let (dir, _daemon, mut ws) = start_in("late", "true", false).await;
    let project = dir.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    // Past one retry, so the folder is watched before the file is written.
    tokio::time::sleep(Duration::from_secs(6)).await;
    std::fs::write(
        project.join("wheel.toml"),
        "[[title.button]]\nid = 'late'\nicon = 'star'\ncommand = 'true'\n",
    )
    .unwrap();
    assert!(
        changed_with(&mut ws, "s1", "late", Duration::from_secs(10)).await,
        "a button in a project folder made after wheeld started never reached the client"
    );
}

/// The next frame on `ws` that `want` picks, within `limit`; every frame read on the way.
async fn frames_until(ws: &mut Ws, limit: Duration, want: impl Fn(&serde_json::Value) -> bool) -> Vec<serde_json::Value> {
    let deadline = tokio::time::Instant::now() + limit;
    let mut seen = vec![];
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, ws.next()).await {
        let Message::Text(text) = frame else { continue };
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let done = want(&value);
        seen.push(value);
        if done {
            return seen;
        }
    }
    panic!("no wanted frame within {limit:?}; saw {seen:?}");
}

fn ids(buttons: &serde_json::Value) -> Vec<String> {
    buttons.as_array().unwrap().iter().map(|b| b["id"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_space_reaches_a_client_with_its_buttons_already_known() {
    let (dir, _daemon, mut ws) = start("first-frame", "true").await;

    // `status` carries every space's list, so the first frame showing `s1` has its buttons.
    ws.send(Message::Text(serde_json::json!({"op": "status", "req": 7}).to_string().into())).await.unwrap();
    let frames = frames_until(&mut ws, Duration::from_secs(10), |v| v["req"] == 7).await;
    let status = frames.last().unwrap();
    assert_eq!(ids(&status["title_buttons"]["s1"]), ["probe"], "status: {status}");

    // A new space whose project adds an entry: its list goes out before the layout listing it.
    let other = dir.0.join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("wheel.toml"), "[[title.button]]\nid = 'deploy'\nicon = 'bolt'\ncommand = 'true'\n").unwrap();
    let create = serde_json::json!({"op": "space_create", "req": 8, "cwd": other, "background": true});
    ws.send(Message::Text(create.to_string().into())).await.unwrap();
    let frames = frames_until(&mut ws, Duration::from_secs(10), |v| {
        v["ev"] == "spaces" && v["spaces"].as_array().unwrap().iter().any(|s| s["id"] != "s1")
    })
    .await;
    let space = frames.last().unwrap()["spaces"].as_array().unwrap().iter().find(|s| s["id"] != "s1").unwrap()["id"].clone();
    let told = frames
        .iter()
        .find(|v| v["ev"] == "title_buttons_changed" && v["space"] == space)
        .unwrap_or_else(|| panic!("no title_buttons_changed for {space} before the layout listing it: {frames:?}"));
    assert_eq!(ids(&told["buttons"]), ["probe", "deploy"], "{told}");
}
