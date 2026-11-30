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
            "id": "s1", "name": "project", "cwd": project, "focus": "p1",
            "root": {"node": "pane", "id": "p1", "kind": "web", "scope": "machine", "name": "viewer"},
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

/// Send `frame` and return the reply carrying `req`, within 10 s.
async fn ask(ws: &mut Ws, frame: serde_json::Value) -> serde_json::Value {
    let req = frame["req"].clone();
    ws.send(Message::Text(frame.to_string().into())).await.unwrap();
    let got = frames_until(ws, Duration::from_secs(10), |m| m["req"] == req).await;
    got.last().cloned().filter(|m| m["req"] == req).expect("no reply")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mode_entry_reaches_clients_and_its_page_is_kept_per_space() {
    let (dir, _daemon, mut ws) = start("modes", "true").await;
    let project = dir.0.join("project");
    std::fs::create_dir_all(project.join(".wheel/artifacts/board")).unwrap();
    std::fs::write(project.join(".wheel/artifacts/board/index.html"), "<p>board</p>").unwrap();
    std::fs::write(
        project.join("wheel.toml"),
        "[artifacts.board]\npath = '.wheel/artifacts/board'\n[[mode]]\nid = 'review'\nlabel = 'Review'\nicon = 'checklist'\nartifact = 'board'\n[[mode]]\nid = 'agents'\nhidden = true\n",
    )
    .unwrap();
    let got = frames_until(&mut ws, Duration::from_secs(10), |m| {
        m["ev"] == "modes_changed" && m["space"] == "s1" && m["modes"].as_array().is_some_and(|l| l.len() == 2)
    })
    .await;
    let modes = &got.last().expect("no modes_changed")["modes"];
    assert_eq!((modes[0]["id"].as_str(), modes[0]["artifact"].as_str()), (Some("review"), Some("board")), "{modes}");
    assert_eq!((modes[1]["id"].as_str(), modes[1]["hidden"].as_bool()), (Some("agents"), Some(true)), "{modes}");

    let page = ask(&mut ws, serde_json::json!({"op": "mode_page", "req": 50, "space": "s1", "mode": "review"})).await;
    assert_eq!(page["ev"], "mode_page", "{page}");
    let id = page["id"].as_str().unwrap().to_string();
    assert_eq!(page["scope"], "project", "{page}");
    let again = ask(&mut ws, serde_json::json!({"op": "mode_page", "req": 51, "space": "s1", "mode": "review"})).await;
    assert_eq!(again["id"].as_str(), Some(id.as_str()), "the same space and mode get the same page: {again}");
    for (req, mode) in [(52, "agents"), (53, "spaces"), (54, "nope")] {
        let refused = ask(&mut ws, serde_json::json!({"op": "mode_page", "req": req, "space": "s1", "mode": mode})).await;
        assert_eq!(refused["ev"], "error", "{mode}: {refused}");
    }

    std::fs::write(project.join("wheel.toml"), "[artifacts.board]\npath = '.wheel/artifacts/board'\n").unwrap();
    frames_until(&mut ws, Duration::from_secs(10), |m| {
        m["ev"] == "modes_changed" && m["space"] == "s1" && m["modes"].as_array().is_some_and(Vec::is_empty)
    })
    .await
    .last()
    .filter(|m| m["ev"] == "modes_changed")
    .expect("removing the entries never reached the client");
    let gone = ask(&mut ws, serde_json::json!({"op": "mode_page", "req": 55, "space": "s1", "mode": "review"})).await;
    assert_eq!(gone["ev"], "error", "a mode the file no longer lists has no page: {gone}");
    let log = std::fs::read_to_string(dir.0.join("wheeld.log")).unwrap();
    assert!(log.contains(&format!("page={id}")) && log.contains("mode page dropped"), "the page ends with its entry");
}
