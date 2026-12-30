//! A client that missed a `pane_reload` finds it in its next `status`: one that was away when the
//! reload was sent, and any client after a page changed while wheeld was down.

use std::collections::BTreeMap;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;
use wheel_proto::{ClientMsg, ServerMsg};

use crate::common::{self, Wheeld};

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
type Marks = BTreeMap<String, u64>;

const PLUGIN: &str = "[plugin]\nid = \"demo\"\nversion = \"1.0.0\"\n\n[[pane]]\nid = \"main\"\ntitle = \"Main\"\npage = \"web/index.html\"\n";

/// A web pane `p1`, its mirror `p2`, a plugin page `p3`, a second web pane `p4` and `p3`'s mirror `p5`.
fn project(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wheel-page-reloads-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let project = dir.join("project");
    for folder in ["site", "other", ".wheel/plugins/demo/web"] {
        std::fs::create_dir_all(project.join(folder)).unwrap();
        std::fs::write(project.join(folder).join("index.html"), "<p>one</p>").unwrap();
    }
    std::fs::write(project.join(".wheel/plugins/demo/wheel-plugin.toml"), PLUGIN).unwrap();
    std::fs::write(project.join("wheel.toml"), "[artifacts.site]\npath = \"site\"\n[artifacts.other]\npath = \"other\"\n").unwrap();
    std::fs::write(dir.join("machine.toml"), "").unwrap();
    let split = |id: &str, a: serde_json::Value, b: serde_json::Value| serde_json::json!({"node": "split", "id": id, "axis": "horizontal", "ratio": 0.5, "a": a, "b": b});
    let web = |id: &str, name: &str| serde_json::json!({"node": "pane", "id": id, "kind": "web", "scope": "project", "name": name, "cwd": project});
    let mirror = |id: &str, source: &str| serde_json::json!({"node": "pane", "id": id, "kind": "mirror", "source": source});
    let plugin = serde_json::json!({"node": "pane", "id": "p3", "kind": "plugin", "plugin": "demo", "pane": "main", "cwd": project});
    let saved = serde_json::json!({
        "spaces": [{"id": "s1", "name": "project", "focus": "p1", "root": split("x1", split("x2", web("p1", "site"), mirror("p2", "p1")), split("x3", plugin, split("x4", web("p4", "other"), mirror("p5", "p3"))))}],
        "next_id": 9,
    });
    std::fs::write(dir.join("spaces.json"), saved.to_string()).unwrap();
    dir
}

/// A wheeld on `dir`, its address, and a connection to it.
async fn run(dir: &Path) -> (Wheeld, String, Ws) {
    let log = dir.join("wheeld.log");
    let _ = std::fs::remove_file(&log);
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let daemon = Wheeld::spawn(
        Command::new(env!("CARGO_BIN_EXE_wheeld"))
            .args(["--listen", &format!("127.0.0.1:{port}"), "--log-dir"])
            .arg(dir)
            .arg("--support-dir")
            .arg(dir)
            .arg("--machine-file")
            .arg(dir.join("machine.toml"))
            .stderr(Stdio::null()),
    );
    // The plugins are read last, so every page's folder is watched by then.
    let started = std::time::Instant::now();
    while !std::fs::read_to_string(&log).is_ok_and(|t| t.contains("plugin watch started")) {
        assert!(started.elapsed() < Duration::from_secs(20), "wheeld never watched the pages: {}", std::fs::read_to_string(&log).unwrap_or_default());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let at = format!("127.0.0.1:{port}");
    let ws = connect(dir, &at).await;
    (daemon, at, ws)
}

async fn connect(dir: &Path, at: &str) -> Ws {
    let token = std::fs::read_to_string(dir.join("token")).unwrap();
    tokio_tungstenite::connect_async(format!("ws://{at}/ws?token={}", token.trim())).await.unwrap().0
}

async fn next(ws: &mut Ws) -> ServerMsg {
    loop {
        let message = tokio::time::timeout(common::HANG, ws.next()).await.expect("wheeld said nothing").unwrap().unwrap();
        if let Message::Text(text) = message {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

/// The marks a client reads.
async fn marks(ws: &mut Ws) -> Marks {
    let ask = ClientMsg::Status { req: Some(1) };
    ws.send(Message::Text(serde_json::to_string(&ask).unwrap().into())).await.unwrap();
    loop {
        if let ServerMsg::Status { reloads, .. } = next(ws).await {
            return reloads;
        }
    }
}

/// The marks once `pane`'s is no longer `was`.
async fn moved(ws: &mut Ws, pane: &str, was: Option<u64>) -> Marks {
    for () in common::until_hung() {
        let now = marks(ws).await;
        if now.get(pane).copied() != was {
            return now;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{pane}'s mark never moved from {was:?}");
}

/// The marks once none has moved for longer than a reload under way takes.
async fn settled(ws: &mut Ws) -> Marks {
    let mut held = marks(ws).await;
    loop {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let now = marks(ws).await;
        if now == held {
            return now;
        }
        held = now;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_away_when_a_page_reloaded_finds_it_in_its_next_status() {
    let dir = project("away");
    let (_daemon, at, mut here) = run(&dir).await;
    let before = settled(&mut here).await;

    std::fs::write(dir.join("project/site/index.html"), "<p>two</p>").unwrap();
    // The connected client hears the page and its mirror, with the mark a later status carries.
    let mut heard = Marks::new();
    while heard.len() < 2 {
        if let ServerMsg::PaneReload { pane, mark } = next(&mut here).await {
            heard.insert(pane, mark);
        }
    }
    let after = marks(&mut connect(&dir, &at).await).await;
    assert_eq!(heard.keys().collect::<Vec<_>>(), ["p1", "p2"]);
    assert_eq!((after["p1"], after["p2"]), (heard["p1"], heard["p2"]));
    assert_ne!(before.get("p1"), after.get("p1"));
    assert_eq!(before.get("p4"), after.get("p4"), "a page that did not change was marked");

    // A plugin page and its mirror hear one reload each, with the mark a status carries.
    std::fs::write(dir.join("project/.wheel/plugins/demo/web/index.html"), "<p>two</p>").unwrap();
    let after = moved(&mut connect(&dir, &at).await, "p3", after.get("p3").copied()).await;
    let mut heard = Vec::new();
    while let Ok(message) = tokio::time::timeout(Duration::from_millis(1500), next(&mut here)).await {
        if let ServerMsg::PaneReload { pane, mark } = message {
            heard.push((pane, mark));
        }
    }
    assert_eq!(heard, [("p5".to_string(), after["p3"]), ("p3".to_string(), after["p3"])], "a mirror hears it before its source");
    assert_eq!(after["p5"], after["p3"]);

    // A reload a person asks for is caught up the same way.
    let ask = ClientMsg::PaneReload { req: Some(2), pane: "p3".into(), set: Default::default(), unset: vec![] };
    here.send(Message::Text(serde_json::to_string(&ask).unwrap().into())).await.unwrap();
    moved(&mut connect(&dir, &at).await, "p3", after.get("p3").copied()).await;
    common::remove(&dir);
}

/// Change `file` (nothing, with none) while wheeld is down: once it runs again the marks of `pages`,
/// and no other's, have moved.
async fn changed_while_down(name: &str, file: Option<&str>, pages: &[&str]) {
    let dir = project(name);
    let (daemon, at, mut ws) = run(&dir).await;
    // p4's page links a page file.
    let token = std::fs::read_to_string(dir.join("token")).unwrap();
    let css = format!("http://{at}/artifacts/p4/.wheel/wheel.css");
    let bearer = format!("Authorization: Bearer {}", token.trim());
    assert!(Command::new("curl").args(["-sf", "-o", "/dev/null", "-H", &bearer, &css]).status().unwrap().success());
    // A change seen live is not taken for one that was missed.
    let before = settled(&mut ws).await;
    for (page, file) in [("p1", "project/site/index.html"), ("p1", "panes/p1/rows.json"), ("p3", "project/.wheel/plugins/demo/web/index.html"), ("p4", "page-files/wheel.css")] {
        let was = marks(&mut ws).await.get(page).copied();
        std::fs::write(dir.join(file), "two").unwrap();
        moved(&mut ws, page, was).await;
    }
    let held = settled(&mut ws).await;
    assert!(["p1", "p2", "p3", "p4", "p5"].iter().all(|p| held.contains_key(*p) && held.get(*p) != before.get(*p)), "{held:?}");
    drop(daemon);

    if let Some(file) = file {
        std::fs::write(dir.join(file), "three").unwrap();
    }
    let (_daemon, _, mut ws) = run(&dir).await;
    if let Some(page) = pages.first() {
        moved(&mut ws, page, held.get(*page).copied()).await;
    }
    let now = settled(&mut ws).await;
    let changed: Vec<&str> = ["p1", "p2", "p3", "p4", "p5"].into_iter().filter(|p| now.get(*p) != held.get(*p)).collect();
    assert_eq!(changed, pages, "{file:?}");
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_with_nothing_changed_moves_no_mark() {
    changed_while_down("nothing", None, &[]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_artifact_changed_while_wheeld_was_down_is_marked_with_its_mirror() {
    changed_while_down("artifact", Some("project/site/index.html"), &["p1", "p2"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_panes_data_changed_while_wheeld_was_down_is_marked() {
    changed_while_down("data", Some("panes/p1/rows.json"), &["p1", "p2"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_page_changed_while_wheeld_was_down_is_marked() {
    changed_while_down("plugin", Some("project/.wheel/plugins/demo/web/index.html"), &["p3", "p5"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_file_changed_while_wheeld_was_down_marks_the_pages_that_link_it() {
    changed_while_down("page-file", Some("page-files/wheel.css"), &["p4"]).await;
}

/// The page of `artifact` that plugin pane `p3` embeds.
async fn embed(ws: &mut Ws, artifact: &str) -> String {
    let ask = ClientMsg::PluginEmbed { req: Some(3), pane: "p3".into(), artifact: artifact.into() };
    ws.send(Message::Text(serde_json::to_string(&ask).unwrap().into())).await.unwrap();
    loop {
        match next(ws).await {
            ServerMsg::PluginEmbed { id, .. } => return id,
            ServerMsg::Error { message, .. } => panic!("{message}"),
            _ => {}
        }
    }
}

/// A client keeps an embedded page while its id is the same, so a wheeld that was killed gives none twice.
#[tokio::test(flavor = "multi_thread")]
async fn an_embedded_page_never_gets_the_id_of_one_before_wheeld_was_killed() {
    let dir = project("embed-id");
    let (daemon, _, mut ws) = run(&dir).await;
    let before = embed(&mut ws, "site").await;
    daemon.kill_alone();
    let (_daemon, _, mut ws) = run(&dir).await;
    assert_ne!(embed(&mut ws, "other").await, before);
    common::remove(&dir);
}
