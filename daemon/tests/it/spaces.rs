//! Spaces over the socket: every change reaches every client as a `spaces` event, a terminal pane
//! runs a shell in its space's directory, closing the last pane leaves one empty pane, and a restarted
//! daemon gets the same layout back with fresh shells.

use crate::common;

use std::path::PathBuf;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use wheel_proto::{
    ArtifactScope, Axis, ClientMsg, Dir, NewPaneKind, Node, PaneKind, ServerMsg, SettingOrigin,
    SpaceInfo, TimerState, WatchInfo, WatchRole,
};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;
const TOKEN: &str = "spaces-test-token";

/// Start a daemon; the handle stops it serving when aborted. Its instance directory is the one
/// holding the state file, as it is in production, so `machine` artifacts land beside the layout.
async fn start_daemon(state_file: Option<PathBuf>) -> (String, common::Daemon) {
    start_daemon_logging(state_file, "/dev/null".into()).await
}

/// [`start_daemon`] with a log path: plugin backends write their logs beside it.
async fn start_daemon_logging(state_file: Option<PathBuf>, log: String) -> (String, common::Daemon) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let instance = instance_dir(state_file.as_deref());
    let state = wheeld::AppState::new(
        log,
        TOKEN.into(),
        instance,
        env!("CARGO_BIN_EXE_wheeld").into(),
    );
    if let Some(path) = state_file {
        common::restore(&state, path).await;
    }
    let daemon = common::Daemon::serve(listener, state);
    (
        format!("ws://{addr}/ws?token={TOKEN}"),
        daemon,
    )
}

/// The daemon instance directory for a run keeping its layout at `state_file`: the directory
/// holding it, as in production, so the run's `machine` artifacts and its panes' data directories
/// land beside the layout. A run saving no layout gets a directory of its own, so two daemons in
/// one test binary never make and remove each other's pane directories.
fn instance_dir(state_file: Option<&std::path::Path>) -> PathBuf {
    state_file
        .and_then(|p| p.parent())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| common::instance_dir("wheel-instance-"))
}

async fn connect(url: &str) -> Ws {
    tokio_tungstenite::connect_async(url).await.unwrap().0
}

async fn recv(ws: &mut Ws) -> ServerMsg {
    recv_within(ws, Some(common::HANG)).await
}

/// [`recv`], giving each frame `limit` to arrive, or waiting as long as it takes with none.
async fn recv_within(ws: &mut Ws, limit: Option<Duration>) -> ServerMsg {
    loop {
        let frame = match limit {
            Some(limit) => tokio::time::timeout(limit, ws.next()).await.expect("daemon replied"),
            None => ws.next().await,
        };
        let frame = frame.unwrap().unwrap();
        if let Message::Text(text) = frame {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

/// Send a request and return its reply, skipping what the daemon sends unprompted.
async fn call(ws: &mut Ws, msg: ClientMsg) -> ServerMsg {
    call_json(ws, serde_json::to_value(&msg).unwrap()).await
}

/// [`call`] for a request written as JSON, for a frame no [`ClientMsg`] can say.
async fn call_json(ws: &mut Ws, msg: serde_json::Value) -> ServerMsg {
    call_json_within(ws, msg, Some(common::HANG)).await
}

/// [`call_json`], giving each frame `limit` as [`recv_within`] does.
async fn call_json_within(ws: &mut Ws, msg: serde_json::Value, limit: Option<Duration>) -> ServerMsg {
    let req = msg["req"].as_u64().expect("a request that wants its reply carries a req");
    ws.send(Message::Text(msg.to_string().into()))
        .await
        .unwrap();
    loop {
        let reply = recv_within(ws, limit).await;
        // Anything else is unprompted, and can arrive ahead of the reply. A test that wants it
        // reads it with `recv` itself.
        if reply.req() == Some(req) {
            return reply;
        }
    }
}

/// `path` as wheeld resolves it: `/tmp` is `/private/tmp` on macOS and itself on Linux.
fn resolved(path: &str) -> String {
    std::fs::canonicalize(path).unwrap().to_string_lossy().into_owned()
}

async fn created(ws: &mut Ws, msg: ClientMsg) -> String {
    match call(ws, msg).await {
        ServerMsg::Created { id, .. } => id,
        other => panic!("expected created, got {other:?}"),
    }
}

async fn ok(ws: &mut Ws, msg: ClientMsg) {
    match call(ws, msg).await {
        ServerMsg::Ok { .. } => {}
        other => panic!("expected ok, got {other:?}"),
    }
}

/// The top-left pane of a space: wheeld keeps no focused pane (ADR-0021), so a test that needs
/// one pane to act on takes this one.
fn first_pane(root: &Node) -> String {
    wheeld::spaces::first_pane(root).to_string()
}

async fn layout(ws: &mut Ws) -> (Vec<SpaceInfo>, Vec<wheel_proto::TermInfo>) {
    match call(ws, ClientMsg::Status { req: Some(99) }).await {
        ServerMsg::Status { spaces, terms, .. } => (spaces, terms),
        other => panic!("expected status, got {other:?}"),
    }
}

fn new_space(cwd: &str) -> ClientMsg {
    ClientMsg::SpaceCreate {
        req: Some(1),
        cwd: Some(cwd.into()),
        name: None,
        focus: true,
        pane: None,
        session: None,
    }
}

fn terminal(pane: &str) -> ClientMsg {
    ClientMsg::PaneSetKind {
        files: None,
        home: None,
        req: Some(2),
        pane: pane.into(),
        kind: NewPaneKind::Terminal,
        artifact: None,
        scope: None,
        url: None,
        plugin: None,
    }
}

/// What `pane` shows, or None when the tree has no such pane.
fn find_kind<'a>(node: &'a Node, pane: &str) -> Option<&'a PaneKind> {
    match node {
        Node::Pane { id, kind, .. } if id == pane => Some(kind),
        Node::Pane { .. } => None,
        Node::Split { a, b, .. } => find_kind(a, pane).or_else(|| find_kind(b, pane)),
    }
}

fn term_of(space: &SpaceInfo, pane: &str) -> Option<String> {
    fn find(node: &Node, pane: &str) -> Option<Option<String>> {
        match node {
            Node::Pane { id, kind, .. } if id == pane => Some(match kind {
                PaneKind::Terminal { term, .. } => Some(term.clone()),
                PaneKind::Empty { .. }
                | PaneKind::Web { .. }
                | PaneKind::Browser { .. }
                | PaneKind::Plugin { .. }
                | PaneKind::Mirror { .. }
                | PaneKind::Files { .. }
                | PaneKind::Agent { .. }
                | PaneKind::Settings { .. }
                | PaneKind::Unknown(_) => None,
            }),
            Node::Pane { .. } => None,
            Node::Split { a, b, .. } => find(a, pane).or_else(|| find(b, pane)),
        }
    }
    space.trees().find_map(|t| find(t, pane)).expect("pane in space")
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_reach_every_client_and_the_last_pane_takes_its_space() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let mut watcher = connect(&url).await;

    let space = created(&mut ws, new_space("/tmp")).await;
    // A new space's title-row buttons go out just before the layout that lists it.
    let ServerMsg::TitleButtonsChanged { space: told, .. } = recv(&mut watcher).await else {
        panic!("watcher gets the new space's title buttons first")
    };
    assert_eq!(told, space);
    let ServerMsg::Spaces { spaces, .. } = recv(&mut watcher).await else {
        panic!("watcher gets the new layout")
    };
    assert_eq!(
        (spaces[0].name.as_str(), spaces[0].first_cwd().unwrap()),
        ("tmp", resolved("/tmp").as_str())
    );
    let Node::Pane {
        id: first,
        kind: PaneKind::Empty { .. },
        ..
    } = spaces[0].root.clone()
    else {
        panic!("a new space holds one empty pane")
    };

    let second = created(
        &mut ws,
        ClientMsg::PaneSplit {
            req: Some(3),
            pane: first.clone(),
            dir: Some(Dir::Down),
            focus: true,
        site: None,
        },
    )
    .await;
    ok(&mut ws, terminal(&second)).await;
    let (spaces, terms) = layout(&mut ws).await;
    let Node::Split {
        axis: Axis::Vertical,
        a,
        b,
        ..
    } = &spaces[0].root
    else {
        panic!("split down stacks the panes")
    };
    assert!(matches!(&**a, Node::Pane { id, .. } if *id == first));
    assert!(matches!(&**b, Node::Pane { id, .. } if *id == second));
    let term = term_of(&spaces[0], &second).expect("terminal pane");
    let info = terms
        .iter()
        .find(|t| t.id == term)
        .expect("terminal is listed");
    assert!(info.alive);
    assert_eq!(info.cwd, resolved("/tmp"));

    ok(
        &mut ws,
        ClientMsg::PaneClose {
            req: Some(4),
            pane: second.clone(),
            force: false,
        },
    )
    .await;
    let (spaces, terms) = layout(&mut ws).await;
    assert!(
        !terms.iter().any(|t| t.id == term),
        "closing the pane killed its terminal"
    );
    assert!(matches!(&spaces[0].root, Node::Pane { id, .. } if *id == first));

    let other = created(&mut ws, new_space("/")).await;
    ok(&mut ws, terminal(&first)).await;
    ok(&mut ws, ClientMsg::PaneClose { req: Some(6), pane: first, force: false }).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces.iter().map(|s| s.id.clone()).collect::<Vec<_>>(), vec![other.clone()], "closing the last pane closes the space");

    // A lone empty pane is a pane: closing it closes its space too.
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    ok(&mut ws, ClientMsg::PaneClose { req: Some(8), pane, force: false }).await;
    assert!(layout(&mut ws).await.0.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_session_with_a_folder_holds_one_empty_pane_and_goes_with_it() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let made = created(&mut ws, ClientMsg::SessionNew { req: Some(2), name: "fresh".into(), dir: Some("/tmp".into()) }).await;
    let held = sessions(&mut ws).await;
    let session = held.iter().find(|s| s.id == made).expect("listed");
    assert_eq!(session.spaces.len(), 1, "{session:?}");
    let (spaces, _) = layout(&mut ws).await;
    let space = spaces.iter().find(|s| s.id == session.spaces[0]).unwrap();
    assert_eq!(space.first_cwd(), Some(resolved("/tmp").as_str()));
    let Node::Pane {
        id,
        kind: PaneKind::Empty { .. },
        ..
    } = space.root.clone()
    else {
        panic!("one empty pane: {space:?}")
    };
    ok(
        &mut ws,
        ClientMsg::PaneClose {
            req: Some(3),
            pane: id,
            force: false,
        },
    )
    .await;
    assert!(
        sessions(&mut ws).await.iter().all(|s| s.id != made),
        "its last tab closed, so the session did"
    );
}

async fn running_in(ws: &mut Ws, pane: &str) -> Vec<wheel_proto::RunningPane> {
    match call(ws, ClientMsg::PaneRunning { req: Some(90), panes: vec![pane.into()] }).await {
        ServerMsg::PanesRunning { running, .. } => running,
        other => panic!("expected panes_running, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_terminal_running_something_counts_as_running() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    assert!(running_in(&mut ws, &pane).await.is_empty(), "an empty pane runs nothing");
    ok(&mut ws, terminal(&pane)).await;
    let (spaces, _) = layout(&mut ws).await;
    let term = term_of(&spaces[0], &pane).expect("terminal pane");
    let idle = wait_running(&mut ws, &pane, false).await;
    assert!(idle.is_empty(), "a shell at its prompt runs nothing: {idle:?}");
    // A background job leaves the shell in the foreground; it still counts.
    common::term_type(&url, TOKEN, &term, b"sleep 60 &\r").await;
    // The person's shell may run a prompt hook of its own beside it for a moment.
    let mut busy = Vec::new();
    for _ in common::until_hung() {
        busy = running_in(&mut ws, &pane).await;
        if busy.iter().any(|r| r.name == "sleep") {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the background sleep never counted: {busy:?}");
}

async fn wait_running(ws: &mut Ws, pane: &str, want: bool) -> Vec<wheel_proto::RunningPane> {
    let mut last = Vec::new();
    for _ in common::until_hung() {
        last = running_in(ws, pane).await;
        if last.is_empty() != want {
            return last;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    last
}

/// A close with `if_empty` is refused once something started in it,
/// so a worker launched into the space in the meantime keeps running.
#[tokio::test(flavor = "multi_thread")]
async fn a_close_if_empty_spares_a_space_something_started_in() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let space = created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    ok(&mut ws, terminal(&pane)).await;
    let close = |if_empty| ClientMsg::SpaceClose {
        req: Some(3),
        id: space.clone(),
        if_empty,
    };
    let refused = call(&mut ws, close(true)).await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if message.contains("no longer empty")),
        "{refused:?}"
    );
    let (spaces, terms) = layout(&mut ws).await;
    assert_eq!(spaces.len(), 1, "the space is still there");
    assert!(terms.iter().any(|t| t.alive), "its terminal still runs");

}

async fn sessions(ws: &mut Ws) -> Vec<wheel_proto::SessionInfo> {
    match call(ws, ClientMsg::Status { req: Some(98) }).await {
        ServerMsg::Status { sessions, .. } => sessions,
        other => panic!("expected status, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_closes_itself_when_its_last_space_leaves_but_never_the_last_session() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let first = created(&mut ws, new_space("/tmp")).await;
    let other = created(
        &mut ws,
        ClientMsg::SessionNew { req: Some(2), name: "other".into(), dir: None },
    )
    .await;
    // A session made empty stays: nothing has left it.
    assert_eq!(sessions(&mut ws).await.len(), 2);

    // Moving its last space to another session closes the one it left.
    ok(
        &mut ws,
        ClientMsg::SessionMove { req: Some(3), space: first.clone(), session: other.clone(), index: None },
    )
    .await;
    let held = sessions(&mut ws).await;
    assert_eq!(held.len(), 1, "the emptied session closed: {held:?}");
    assert_eq!(held[0].id, other);

    // Closing the last space of the only session leaves that session.
    ok(&mut ws, ClientMsg::SpaceClose { req: Some(4), id: first, if_empty: false }).await;
    let held = sessions(&mut ws).await;
    assert_eq!(held.len(), 1, "the last session stays: {held:?}");
    assert!(held[0].spaces.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pane_keeps_its_exited_terminal_until_the_pane_goes() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = wheeld::spaces::first_pane(&spaces[0].root).to_string();
    ok(&mut ws, terminal(&pane)).await;
    let (spaces, _) = layout(&mut ws).await;
    let term = term_of(&spaces[0], &pane).expect("terminal pane");

    let refused = call(
        &mut ws,
        ClientMsg::TermClose {
            req: Some(3),
            id: term.clone(),
        },
    )
    .await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if message.contains("belongs to a pane")),
        "term_close refuses a pane's terminal: {refused:?}"
    );

    common::term_type(&url, TOKEN, &term, b"exit 3\r").await;
    let mut alive = true;
    for _ in common::until_hung() {
        let (_, terms) = layout(&mut ws).await;
        let info = terms
            .iter()
            .find(|t| t.id == term)
            .expect("the pane's terminal stays listed after its shell exits");
        alive = info.alive;
        if !alive {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!alive, "the shell exited");

    // The pane replays its shell's exit, and delivering it does not drop the terminal.
    let mut stream = common::term_attach(&url, TOKEN, &term).await;
    loop {
        match common::term_next(&mut stream).await {
            common::TermFrame::Said(wheel_proto::TermStreamMsg::Exited { code }) => {
                assert_eq!(code, Some(3));
                break;
            }
            common::TermFrame::Closed => panic!("the stream closed with no exit"),
            _ => {}
        }
    }
    let (_, terms) = layout(&mut ws).await;
    assert!(terms.iter().any(|t| t.id == term && !t.alive));

    ok(&mut ws, ClientMsg::PaneClose { req: Some(5), pane, force: false }).await;
    let (_, terms) = layout(&mut ws).await;
    assert!(terms.is_empty(), "closing the pane forgot its terminal");
}

/// The space's process list, the way `wheel space ps` asks for it.
async fn procs_of(ws: &mut Ws, space: &str) -> Vec<wheel_proto::ProcInfo> {
    match call(
        ws,
        ClientMsg::SpaceProcs {
            req: Some(7),
            space: space.into(),
        },
    )
    .await
    {
        ServerMsg::Procs { procs, .. } => procs,
        other => panic!("expected procs, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_space_lists_the_processes_its_panes_started_and_stops_one() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let space = spaces[0].id.clone();
    let pane = wheeld::spaces::first_pane(&spaces[0].root).to_string();
    ok(&mut ws, terminal(&pane)).await;
    let (spaces, _) = layout(&mut ws).await;
    let term = term_of(&spaces[0], &pane).expect("terminal pane");
    common::term_type(&url, TOKEN, &term, b"sleep 4242\r").await;

    let mut found = None;
    for _ in common::until_hung() {
        found = procs_of(&mut ws, &space)
            .await
            .into_iter()
            .find(|p| p.command == "sleep 4242");
        if found.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let sleeper = found.expect("sleep 4242 is listed under its pane");
    assert_eq!(sleeper.pane.as_deref(), Some(pane.as_str()));
    assert_eq!(sleeper.how.as_deref(), Some("typed in the terminal"));
    assert_eq!(sleeper.name, "sleep 4242");

    let refused = call(
        &mut ws,
        ClientMsg::ProcStop {
            req: Some(8),
            space: space.clone(),
            pid: 1,
            force: false,
        },
    )
    .await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if message.contains("not running under")),
        "a pid outside the space is refused: {refused:?}"
    );

    ok(
        &mut ws,
        ClientMsg::ProcStop {
            req: Some(9),
            space: space.clone(),
            pid: sleeper.pid,
            force: false,
        },
    )
    .await;
    let mut gone = false;
    for _ in common::until_hung() {
        if !procs_of(&mut ws, &space)
            .await
            .iter()
            .any(|p| p.pid == sleeper.pid)
        {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gone, "the stopped process left the list");
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_requests_are_refused() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    for msg in [
        new_space("relative/dir"),
        new_space("/no/such/dir/anywhere"),
        ClientMsg::PaneClose {
            req: Some(7),
            pane: "p404".into(),
            force: false,
        },
        ClientMsg::SplitRatio {
            req: Some(8),
            split: "x1".into(),
            ratio: 0.95,
        },
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(9),
            pane: "p404".into(),
            kind: NewPaneKind::Web,
            artifact: None,
            scope: None,
            url: None,
            plugin: None,
        },
    ] {
        assert!(
            matches!(call(&mut ws, msg.clone()).await, ServerMsg::Error { .. }),
            "{msg:?} is refused"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn recent_directories_list_newest_first_once_each_and_survive_a_restart() {
    let dir = std::env::temp_dir().join(format!("wheel-recent-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let state_file = dir.join("spaces.json");
    let recent = |msg: ServerMsg| match msg {
        ServerMsg::DirRecent { dirs, .. } => dirs.into_iter().map(|d| d.dir).collect::<Vec<_>>(),
        other => panic!("expected dir_recent, got {other:?}"),
    };

    let (url, first_daemon) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    let ask = ClientMsg::DirRecent { req: Some(7) };
    assert!(recent(call(&mut ws, ask.clone()).await).is_empty());
    let (tmp, var) = (resolved("/tmp"), resolved("/var"));
    for cwd in [&tmp, &var, &tmp] {
        let id = created(&mut ws, new_space(cwd)).await;
        ok(
            &mut ws,
            ClientMsg::SpaceClose {
                req: Some(8),
                id,
                if_empty: false,
            },
        )
        .await;
    }
    let want = vec![tmp, var];
    assert_eq!(recent(call(&mut ws, ask.clone()).await), want);
    drop(ws);
    first_daemon.abort();

    let (url, _) = start_daemon(Some(state_file)).await;
    let mut ws = connect(&url).await;
    assert_eq!(recent(call(&mut ws, ask).await), want);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recent_folder_under_two_spellings_is_one_row_with_its_name_on_disk() {
    let dir = std::env::temp_dir().join(format!("wheel-spelling-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Proj")).unwrap();
    let dir = std::fs::canonicalize(&dir).unwrap();
    let real = dir.join("Proj").display().to_string();
    // A second spelling: other letter case where the disk ignores case, a symlink where it does not.
    let other = if cfg!(target_os = "macos") {
        dir.join("proj")
    } else {
        std::os::unix::fs::symlink(&real, dir.join("link")).unwrap();
        dir.join("link")
    }
    .display()
    .to_string();
    let state_file = dir.join("spaces.json");
    let recent = |msg: ServerMsg| match msg {
        ServerMsg::DirRecent { dirs, .. } => dirs.into_iter().map(|d| d.dir).collect::<Vec<_>>(),
        other => panic!("expected dir_recent, got {other:?}"),
    };
    let ask = ClientMsg::DirRecent { req: Some(7) };

    let (url, first_daemon) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&real)).await;
    // A folder picked for a pane arrives as typed; the pane and the list both take the name on disk.
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    let start = ClientMsg::PaneStart {
        req: Some(5),
        pane: pane.clone(),
        kind: wheel_proto::StartKind::Terminal,
        message: None,
        agent: None,
        model: None,
        permission_mode: None,
        sandbox: None,
        dir: Some(other.clone()),
    };
    call(&mut ws, start).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(cwd_of(&spaces[0], &pane), Some(real.clone()));
    assert_eq!(recent(call(&mut ws, ask.clone()).await), std::slice::from_ref(&real));
    drop(ws);
    first_daemon.abort();

    // A list saved with both spellings loads as one row.
    let mut saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    saved["recent"] = serde_json::json!([
        {"dir": other, "opened_ms": 2},
        {"dir": real, "opened_ms": 1},
    ]);
    std::fs::write(&state_file, saved.to_string()).unwrap();
    let (url, _) = start_daemon(Some(state_file)).await;
    let mut ws = connect(&url).await;
    assert_eq!(recent(call(&mut ws, ask).await), [real]);
    common::remove(&dir);
}

/// The directory of `pane`, in whichever tree of `space` holds it.
fn cwd_of(space: &SpaceInfo, pane: &str) -> Option<String> {
    space.pane_cwd(pane).map(str::to_string)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_space_made_without_a_directory_is_in_home_and_named_space_n() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let none = |req| ClientMsg::SpaceCreate {
        req: Some(req),
        cwd: None,
        name: None,
        focus: false,
        pane: None,
        session: None,
    };
    created(&mut ws, none(1)).await;
    created(&mut ws, none(2)).await;
    let (spaces, _) = layout(&mut ws).await;
    let home = std::env::var("HOME").unwrap();
    assert_eq!(
        spaces.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["Space 1", "Space 2"]
    );
    for space in &spaces {
        assert_eq!(space.first_cwd(), Some(home.as_str()), "{space:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_space_follows_its_first_pane_s_folder_until_renamed_and_a_split_starts_beside_it() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let (tmp, var) = (resolved("/tmp"), resolved("/var"));
    let id = created(&mut ws, new_space(&tmp)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces[0].name, "tmp");
    let first = first_pane(&spaces[0].root);
    let start = |pane: &str, dir: &str| ClientMsg::PaneStart {
        req: Some(5),
        pane: pane.into(),
        kind: wheel_proto::StartKind::Terminal,
        message: None,
        agent: None,
        model: None,
        permission_mode: None,
        sandbox: None,
        dir: Some(dir.into()),
    };
    // A split copies the directory of the pane it names.
    let beside = created(
        &mut ws,
        ClientMsg::PaneSplit {
            req: Some(3),
            pane: first.clone(),
            dir: Some(Dir::Right),
            focus: false,
            site: None,
        },
    )
    .await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(cwd_of(&spaces[0], &beside), Some(tmp.clone()));
    // A folder picked for the first pane renames the space; one picked for another pane does not.
    call(&mut ws, start(&beside, &var)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(
        (spaces[0].name.as_str(), cwd_of(&spaces[0], &beside)),
        ("tmp", Some(var.clone()))
    );
    call(&mut ws, start(&first, &var)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces[0].name, "var");
    // A renamed space keeps its name.
    ok(
        &mut ws,
        ClientMsg::SpaceRename {
            req: Some(6),
            space: id,
            name: "mine".into(),
        },
    )
    .await;
    call(&mut ws, start(&first, &tmp)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(
        (spaces[0].name.as_str(), cwd_of(&spaces[0], &first)),
        ("mine", Some(tmp))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_daemon_restores_the_layout_with_fresh_shells() {
    let dir = std::env::temp_dir().join(format!("wheel-spaces-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let state_file = dir.join("spaces.json");

    let (url, first_daemon) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let left = first_pane(&spaces[0].root);
    let right = created(
        &mut ws,
        ClientMsg::PaneSplit {
            req: Some(3),
            pane: left.clone(),
            dir: Some(Dir::Right),
            focus: true,
        site: None,
        },
    )
    .await;
    ok(&mut ws, terminal(&right)).await;
    let (before, _) = layout(&mut ws).await;
    let Node::Split { id: split, .. } = &before[0].root else {
        panic!("split")
    };
    ok(
        &mut ws,
        ClientMsg::SplitRatio {
            req: Some(4),
            split: split.clone(),
            ratio: 0.3,
        },
    )
    .await;
    let old_term = term_of(&before[0], &right).unwrap();
    // A pane closed before the restart: its id must never come back.
    let closed = created(
        &mut ws,
        ClientMsg::PaneSplit {
            req: Some(5),
            pane: left.clone(),
            dir: Some(Dir::Down),
            focus: true,
        site: None,
        },
    )
    .await;
    ok(
        &mut ws,
        ClientMsg::PaneClose {
            req: Some(6),
            pane: closed.clone(),
            force: false,
        },
    )
    .await;
    // Stop the first daemon before the second reads the file, so only one ever writes it.
    drop(ws);
    first_daemon.abort();

    let (url, _) = start_daemon(Some(state_file)).await;
    let mut ws = connect(&url).await;
    let (after, terms) = layout(&mut ws).await;
    let Node::Split { id, ratio, a, .. } = &after[0].root else {
        panic!("split restored")
    };
    assert_eq!((id, *ratio), (split, 0.3));
    assert!(matches!(&**a, Node::Pane { id, kind: PaneKind::Empty { .. }, .. } if *id == left));
    let new_term = term_of(&after[0], &right).expect("still a terminal pane");
    assert_ne!(new_term, old_term, "a new shell, under a new id");
    // In the directory the stop's save sampled the shell in: /tmp, which macOS resolves.
    let tmp = std::fs::canonicalize("/tmp").unwrap();
    assert!(terms.iter().any(|t| t.id == new_term
        && t.alive
        && std::fs::canonicalize(&t.cwd).is_ok_and(|cwd| cwd == tmp)));

    // Ids come from one counter that survives the restart: everything made after it is
    // numbered above the pane closed before it.
    let num = |id: &str| id[1..].parse::<u64>().unwrap();
    let third = created(
        &mut ws,
        ClientMsg::PaneSplit {
            req: Some(7),
            pane: left.clone(),
            dir: Some(Dir::Down),
            focus: true,
        site: None,
        },
    )
    .await;
    for id in [&new_term, &third] {
        assert!(num(id) > num(&closed), "{id} is numbered after {closed}");
    }
    common::remove(&dir);
}

/// The command terminal pane `pane` keeps, as the layout lists it.
async fn command_of(ws: &mut Ws, pane: &str) -> Option<String> {
    let (spaces, _) = layout(ws).await;
    match spaces.iter().find_map(|s| find_kind(&s.root, pane)) {
        Some(PaneKind::Terminal { command, .. }) => command.clone(),
        other => panic!("{pane} is not a terminal: {other:?}"),
    }
}

/// The lines of `file`, once it holds `n` of them.
async fn lines_when(file: &std::path::Path, n: usize) -> Vec<String> {
    let deadline = std::time::Instant::now() + common::HANG;
    loop {
        let lines: Vec<String> = std::fs::read_to_string(file)
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect();
        if lines.len() >= n {
            return lines;
        }
        assert!(std::time::Instant::now() < deadline, "{} holds {lines:?}, not {n} lines", file.display());
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restored_pane_runs_its_still_running_command_again_and_a_hand_made_one_runs_nothing() {
    let dir = std::env::temp_dir().join(format!("wheel-rerun-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let state_file = dir.join("spaces.json");
    let marker = dir.join("marker");
    let command = format!("echo ran >> '{}'; cat", marker.display());

    let (url, first_daemon) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(dir.to_str().unwrap())).await;
    let (spaces, _) = layout(&mut ws).await;
    let hand = first_pane(&spaces[0].root);
    ok(&mut ws, terminal(&hand)).await;
    let run = created(
        &mut ws,
        ClientMsg::PaneRun {
            req: Some(3),
            pane: hand.clone(),
            command: command.clone(),
            focus: false,
            site: None,
            exec: false,
        },
    )
    .await;
    lines_when(&marker, 1).await;
    // Recorded as the pane's command and saved with the layout; the hand-made pane has none.
    assert_eq!(command_of(&mut ws, &run).await.as_deref(), Some(command.as_str()));
    assert_eq!(command_of(&mut ws, &hand).await, None);
    let saved = std::fs::read_to_string(&state_file).unwrap();
    assert!(saved.contains("\"command\""), "{saved}");
    drop(ws);
    first_daemon.abort();

    let (url, _) = start_daemon(Some(state_file)).await;
    let mut ws = connect(&url).await;
    // Typed again into the restored pane's new shell, which keeps it while it runs.
    assert_eq!(lines_when(&marker, 2).await, ["ran", "ran"]);
    assert_eq!(command_of(&mut ws, &run).await.as_deref(), Some(command.as_str()));
    assert_eq!(command_of(&mut ws, &hand).await, None);
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restore_does_not_type_again_a_command_that_runs_sudo_or_a_deny_rule_matches() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = std::env::temp_dir().join(format!("wheel-refused-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let state_file = dir.join("spaces.json");
    // A stand-in named sudo, so nothing runs as root. It runs until its terminal closes: one that ended
    // on its own would be dropped from its pane, and the restore would have no refusal to say.
    let script = "#!/bin/sh\necho ran >> \"$1\"\nexec cat\n";
    for name in ["sudo", "serve"] {
        std::fs::write(dir.join(name), script).unwrap();
        std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let commands = ["sudo", "serve", "serve"]
        .into_iter()
        .zip(["privileged", "plain", "denied"])
        .map(|(program, marker)| (format!("{}/{program} '{}'", dir.display(), dir.join(marker).display()), dir.join(marker)))
        .collect::<Vec<_>>();

    let (url, first_daemon) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(dir.to_str().unwrap())).await;
    let (spaces, _) = layout(&mut ws).await;
    let hand = first_pane(&spaces[0].root);
    let mut panes = Vec::new();
    for (req, (command, marker)) in (3..).zip(&commands) {
        let run = ClientMsg::PaneRun {
            req: Some(req),
            pane: hand.clone(),
            command: command.clone(),
            focus: false,
            site: None,
            exec: false,
        };
        panes.push(created(&mut ws, run).await);
        lines_when(marker, 1).await;
    }
    drop(ws);
    first_daemon.abort();
    std::fs::write(dir.join("wheel.toml"), "[restore]\ndeny = [\"*/serve */denied\"]\n").unwrap();

    let (url, _) = start_daemon(Some(state_file)).await;
    let mut ws = connect(&url).await;
    assert_eq!(lines_when(&commands[1].1, 2).await, ["ran", "ran"]);
    assert_eq!(command_of(&mut ws, &panes[1]).await.as_deref(), Some(commands[1].0.as_str()));
    for (at, why) in [(0, "it runs sudo"), (2, "the deny rule")] {
        assert_eq!(command_of(&mut ws, &panes[at]).await, None);
        let (spaces, _) = layout(&mut ws).await;
        let term = spaces.iter().find_map(|s| term_of(s, &panes[at])).expect("still a terminal pane");
        let mut stream = common::term_attach(&url, TOKEN, &term).await;
        let mut shown = String::new();
        while !shown.contains(why) {
            match common::term_next(&mut stream).await {
                common::TermFrame::Bytes(bytes) => shown.push_str(&String::from_utf8_lossy(&bytes)),
                common::TermFrame::Closed => panic!("the stream closed before saying why: {shown}"),
                _ => {}
            }
        }
    }
    // Long enough for a shell to have read and run a typed line.
    tokio::time::sleep(Duration::from_secs(2)).await;
    for at in [0, 2] {
        assert_eq!(lines_when(&commands[at].1, 1).await, ["ran"]);
    }
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_ended_is_dropped_and_a_restore_does_not_run_it() {
    let dir = std::env::temp_dir().join(format!("wheel-oneshot-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let state_file = dir.join("spaces.json");
    let marker = dir.join("marker");
    // It prints while it holds the terminal, then ends and gives the shell its prompt back.
    let command = format!("sh -c 'echo once >> {}; echo printed; sleep 1'", marker.display());

    let (url, first_daemon) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(dir.to_str().unwrap())).await;
    let (spaces, _) = layout(&mut ws).await;
    let left = first_pane(&spaces[0].root);
    let run = created(
        &mut ws,
        ClientMsg::PaneRun {
            req: Some(3),
            pane: left,
            command: command.clone(),
            focus: false,
            site: None,
            exec: false,
        },
    )
    .await;
    lines_when(&marker, 1).await;
    let deadline = std::time::Instant::now() + common::HANG;
    while command_of(&mut ws, &run).await.is_some() {
        assert!(std::time::Instant::now() < deadline, "the ended command was never dropped");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    drop(ws);
    first_daemon.abort();

    let (url, _) = start_daemon(Some(state_file)).await;
    let mut ws = connect(&url).await;
    let (spaces, _) = layout(&mut ws).await;
    assert!(term_of(&spaces[0], &run).is_some(), "still a terminal pane");
    assert_eq!(command_of(&mut ws, &run).await, None);
    // Long enough for a shell to have read and run a typed line.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(lines_when(&marker, 1).await, ["once"]);
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pane_of_unknown_kind_survives_restore_and_save() {
    let dir = std::env::temp_dir().join(format!("wheel-unknown-kind-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let state_file = dir.join("spaces.json");
    let hologram = serde_json::json!({"node": "pane", "id": "p9", "kind": "hologram", "depth": 3, "cwd": resolved("/tmp")});
    // The pane keeps every field the daemon did not read.
    let held = serde_json::json!({"node": "pane", "id": "p9", "kind": "hologram", "depth": 3, "cwd": resolved("/tmp")});
    let saved = serde_json::json!({
        "spaces": [{
            "id": "s1", "name": "tmp", "focus": "p2",
            "root": {"node": "split", "id": "x3", "axis": "horizontal", "ratio": 0.5,
                     "a": {"node": "pane", "id": "p2", "kind": "empty"}, "b": hologram},
        }],
        "next_id": 10,
    });
    std::fs::write(&state_file, saved.to_string()).unwrap();

    // The daemon starts, and clients see the pane exactly as it was saved.
    let (url, _) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    let (spaces, _) = layout(&mut ws).await;
    let Node::Split { b, .. } = &spaces[0].root else {
        panic!("split")
    };
    assert_eq!(serde_json::to_value(&**b).unwrap(), held);

    // Saving after another change writes it back unchanged.
    ok(&mut ws, terminal("p2")).await;
    let on_disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    assert_eq!(on_disk["spaces"][0]["root"]["b"], held);

    // It can be turned into a terminal, and closed.
    ok(&mut ws, terminal("p9")).await;
    let (spaces, _) = layout(&mut ws).await;
    assert!(term_of(&spaces[0], "p9").is_some());
    ok(
        &mut ws,
        ClientMsg::PaneClose {
            req: Some(3),
            pane: "p9".into(),
            force: false,
        },
    )
    .await;
    let (spaces, _) = layout(&mut ws).await;
    assert!(matches!(&spaces[0].root, Node::Pane { id, .. } if id == "p2"));
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restore_sweeps_pane_data_directories_no_layout_names() {
    let dir = std::env::temp_dir().join(format!("wheel-sweep-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let state_file = dir.join("spaces.json");
    let panes = dir.join("panes");
    // p1 shows an artifact; p7 is left over from a pane the layout no longer has.
    std::fs::create_dir_all(panes.join("p1")).unwrap();
    std::fs::write(panes.join("p1/rows.json"), "[1]").unwrap();
    std::fs::create_dir_all(panes.join("p7/sub")).unwrap();
    std::fs::write(panes.join("p7/sub/rows.json"), "[7]").unwrap();
    let saved = serde_json::json!({
        "spaces": [{
            "id": "s1", "name": "tmp", "cwd": "/tmp", "focus": "p1",
            "root": {"node": "pane", "id": "p1", "kind": "web", "scope": "machine", "name": "viewer"},
        }],
        "next_id": 2,
    });
    std::fs::write(&state_file, saved.to_string()).unwrap();

    let (_, serving) = start_daemon(Some(state_file)).await;
    assert!(!panes.join("p7").exists(), "the unnamed directory is swept");
    assert_eq!(
        std::fs::read_to_string(panes.join("p1/rows.json")).unwrap(),
        "[1]",
        "the named pane's directory is intact"
    );
    serving.abort();
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_an_agent_program_agent_panes_neither_start_nor_vanish() {
    let dir = std::env::temp_dir().join(format!("wheel-no-agent-cmd-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let state_file = dir.join("spaces.json");
    let agent = serde_json::json!({"node": "pane", "id": "p2", "kind": "agent", "agent": "w5", "harness": "claude", "cwd": resolved("/tmp")});
    let held = agent.clone();
    let saved = serde_json::json!({
        "spaces": [{"id": "s1", "name": "tmp", "focus": "p2", "root": agent}],
        "next_id": 10,
    });
    std::fs::write(&state_file, saved.to_string()).unwrap();

    // A saved agent pane stays as saved, so a later start with its program found runs it again.
    let state = wheeld::AppState::new(
        "/dev/null".into(),
        TOKEN.into(),
        dir.clone(),
        env!("CARGO_BIN_EXE_wheeld").into(),
    );
    let missing = dir.join("no-such-claude");
    state
        .setting_set(
            "agent.claude.command",
            missing.to_str().unwrap(),
            None,
            true,
        )
        .unwrap();
    common::restore(&state, state_file.clone()).await;
    assert_eq!(
        serde_json::to_value(&state.spaces().spaces[0].root).unwrap(),
        held
    );

    // An agent that cannot start leaves no pane behind.
    let error = state
        .pane_start(
            "s1",
            None,
            wheel_proto::StartKind::Agent,
            wheeld::spaces::StartOptions {
                message: Some("task".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(
        error.contains("agent claude cannot start") && error.contains("no-such-claude"),
        "{error}"
    );
    assert_eq!(
        serde_json::to_value(&state.spaces().spaces[0].root).unwrap(),
        held
    );
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_agent_pane_with_a_mode_its_agent_lacks_is_kept_and_not_started() {
    let dir = std::env::temp_dir().join(format!("wheel-bad-mode-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let state_file = dir.join("spaces.json");
    let agent = serde_json::json!({"node": "pane", "id": "p2", "kind": "agent", "agent": "w5", "harness": "claude", "permission_mode": "yolo", "cwd": resolved("/tmp")});
    let saved = serde_json::json!({
        "spaces": [{"id": "s1", "name": "tmp", "focus": "p2", "root": agent}],
        "next_id": 10,
    });
    std::fs::write(&state_file, saved.to_string()).unwrap();
    let state = wheeld::AppState::new(
        "/dev/null".into(),
        TOKEN.into(),
        dir.clone(),
        env!("CARGO_BIN_EXE_wheel-fake-agent").into(),
    );
    common::restore(&state, state_file.clone()).await;
    // The pane is kept as saved, and no agent runs in it.
    let root = serde_json::to_value(&state.listing().spaces[0].root).unwrap();
    assert_eq!(root["permission_mode"], "yolo", "{root}");
    assert!(root.get("state").is_none(), "{root}");
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_that_fails_leaves_the_person_where_they_were() {
    let dir = std::env::temp_dir().join(format!("wheel-failed-start-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let state_file = dir.join("spaces.json");
    let pane = |id: &str| serde_json::json!({"node": "pane", "id": id, "kind": "empty"});
    let saved = serde_json::json!({
        "spaces": [
            {"id": "s1", "name": "one", "cwd": "/tmp", "focus": "p2", "root": pane("p2")},
            {"id": "s2", "name": "two", "cwd": "/tmp", "focus": "p3", "root": pane("p3")},
        ],
        "next_id": 10,
    });
    std::fs::write(&state_file, saved.to_string()).unwrap();
    let state = wheeld::AppState::new(
        "/dev/null".into(),
        TOKEN.into(),
        dir.clone(),
        env!("CARGO_BIN_EXE_wheeld").into(),
    );
    state
        .setting_set(
            "agent.claude.command",
            dir.join("no-such-claude").to_str().unwrap(),
            None,
            true,
        )
        .unwrap();
    common::restore(&state, state_file.clone()).await;
    let before = serde_json::to_value(state.spaces()).unwrap();

    // The agent's program is missing, so the agent cannot start. Splitting space one for it showed that
    // space and focused the new pane; the refusal puts the person back in space two.
    state
        .pane_start(
            "s1",
            None,
            wheel_proto::StartKind::Agent,
            Default::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(serde_json::to_value(state.spaces()).unwrap(), before);
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_known_pane_keeps_fields_a_newer_build_added() {
    let dir = std::env::temp_dir().join(format!("wheel-extra-fields-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let state_file = dir.join("spaces.json");
    let saved = serde_json::json!({
        "spaces": [{
            "id": "s1", "name": "tmp", "cwd": "/tmp", "focus": "p2",
            "root": {"node": "split", "id": "x3", "axis": "horizontal", "ratio": 0.5,
                     "a": {"node": "pane", "id": "p2", "kind": "empty"},
                     "b": {"node": "pane", "id": "p4", "kind": "terminal", "term": "t1", "extra": 1}},
        }],
        "next_id": 10,
    });
    std::fs::write(&state_file, saved.to_string()).unwrap();

    // The daemon gives p4 a new shell and keeps the field it does not know.
    let (url, _) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    ok(&mut ws, terminal("p2")).await;
    let on_disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    let p4 = &on_disk["spaces"][0]["root"]["b"];
    assert_eq!(p4["extra"], 1);
    assert_eq!(p4["kind"], "terminal");
    assert_ne!(p4["term"], "t1", "restore opened a new shell");

    // Choosing a new kind replaces the pane's content, unknown fields included.
    ok(&mut ws, terminal("p4")).await;
    let on_disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    assert!(on_disk["spaces"][0]["root"]["b"].get("extra").is_none());
    common::remove(&dir);
}

/// Make `name` an artifact in the `wheel.toml` in `dir`: an `[artifacts.<name>]` entry naming
/// `path`, with `extra` (TOML lines) beside it — the whole definition, as a person writes it. An
/// entry already there is replaced, and every other line of the file stays.
fn register(dir: &std::path::Path, name: &str, path: &std::path::Path, extra: &str) {
    let file = dir.join("wheel.toml");
    let mut doc: toml::Table = std::fs::read_to_string(&file)
        .map(|text| text.parse().unwrap())
        .unwrap_or_default();
    let entry: toml::Table = format!("path = {:?}\n{extra}", path.display().to_string())
        .parse()
        .unwrap();
    doc.entry("artifacts")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .unwrap()
        .insert(name.into(), toml::Value::Table(entry));
    std::fs::write(file, toml::to_string(&doc).unwrap()).unwrap();
}

/// A raw `GET` to the daemon's HTTP side, with extra header lines: the status code and the rest
/// of the response, headers included.
async fn http_get(addr: &str, target: &str, headers: &str) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let request =
        format!("GET {target} HTTP/1.1\r\nHost: {addr}\r\n{headers}Connection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    (response[9..12].parse().unwrap(), response)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_web_pane_serves_its_artifact_and_reloads_on_change() {
    let dir = std::env::temp_dir().join(format!("wheel-web-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // A project artifact, made by hand: a folder, and the entry naming it in the space's own
    // `wheel.toml`.
    let site = dir.join("site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.html"), "<p>one</p>").unwrap();
    register(&dir, "site", std::path::Path::new("site"), "");
    // The layout saves in `inst` under `dir`, so that is the instance directory: the pane data
    // directories this test looks at go with `dir` when it is removed.
    let inst = dir.join("inst");
    std::fs::create_dir_all(&inst).unwrap();
    let (url, _) = start_daemon(Some(inst.join("spaces.json"))).await;
    let addr = url
        .trim_start_matches("ws://")
        .split('/')
        .next()
        .unwrap()
        .to_string();
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&dir.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    let web = |artifact: Option<&str>| ClientMsg::PaneSetKind {
        files: None,
        home: None,
        req: Some(10),
        pane: pane.clone(),
        kind: NewPaneKind::Web,
        artifact: artifact.map(str::to_string),
        scope: None,
        url: None,
        plugin: None,
    };
    assert!(
        matches!(call(&mut ws, web(None)).await, ServerMsg::Error { .. }),
        "web needs an artifact"
    );
    // No scope-and-name input names a folder outside the two roots: anything but one plain name
    // is refused before a folder is computed, and a name nowhere is refused rather than guessed.
    for bad in ["/etc", "..", ".", "../out", "a/b", ".env", "", "nosuch"] {
        match call(&mut ws, web(Some(bad))).await {
            ServerMsg::Error { .. } => {}
            other => panic!("{bad:?} is not an artifact this space has, got {other:?}"),
        }
    }
    // A bare name resolves project, then machine. The same name in the machine root does not win,
    // and the pane stores the scope that won, so a project shadows a wider artifact with its own
    // and the saved layout never re-resolves.
    let machine = inst.join("artifacts/site");
    std::fs::create_dir_all(&machine).unwrap();
    std::fs::write(machine.join("index.html"), "<p>machine</p>").unwrap();
    register(&inst, "site", &machine, "");
    ok(&mut ws, web(Some("site"))).await;
    let (spaces, _) = layout(&mut ws).await;
    assert!(matches!(
        find_kind(&spaces[0].root, &pane),
        Some(PaneKind::Web { artifact, .. })
            if artifact.scope() == wheel_proto::ArtifactScope::Project && artifact.name() == "site"
    ));
    // A pinned scope takes that root whichever others have the name: `machine` over the project
    // `site` a bare name would take, and back.
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(11),
            pane: pane.clone(),
            kind: NewPaneKind::Web,
            artifact: Some("site".into()),
            scope: Some(wheel_proto::ArtifactScope::Machine),
            url: None,
            plugin: None,
        },
    )
    .await;
    let (spaces, _) = layout(&mut ws).await;
    assert!(matches!(
        find_kind(&spaces[0].root, &pane),
        Some(PaneKind::Web { artifact, .. })
            if artifact.scope() == wheel_proto::ArtifactScope::Machine && artifact.name() == "site"
    ));
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(11),
            pane: pane.clone(),
            kind: NewPaneKind::Web,
            artifact: Some("site".into()),
            scope: Some(wheel_proto::ArtifactScope::Project),
            url: None,
            plugin: None,
        },
    )
    .await;
    let (spaces, _) = layout(&mut ws).await;
    assert!(matches!(
        find_kind(&spaces[0].root, &pane),
        Some(PaneKind::Web { artifact, .. })
            if artifact.scope() == wheel_proto::ArtifactScope::Project && artifact.name() == "site"
    ));

    std::fs::write(site.join(".env"), "SECRET=1").unwrap();
    let page = format!("/artifacts/{pane}/index.html");
    let folder = format!("/artifacts/{pane}/");
    // A token in the URL is traded for a cookie, and the page loads again without it.
    let (status, response) = http_get(&addr, &format!("{page}?token={TOKEN}"), "").await;
    assert_eq!(status, 303);
    assert!(
        response.contains(&format!("location: {page}\r\n")),
        "{response}"
    );
    let set = response.lines().find_map(|l| l.strip_prefix("set-cookie: wheel_token=")).expect("a cookie");
    let (traded, attributes) = set.split_once("; ").unwrap();
    assert!(traded.starts_with(&format!("page~-~{pane}~")), "{response}");
    assert_eq!(attributes, format!("Path=/artifacts/{pane}/; HttpOnly; SameSite=Strict"));
    assert_eq!(http_get(&addr, &page, &format!("Cookie: wheel_token={traded}\r\n")).await.0, 200);
    let cookie = format!("Cookie: wheel_token={TOKEN}\r\n");
    let (status, response) = http_get(&addr, &page, &cookie).await;
    assert_eq!(status, 200);
    assert!(response.ends_with("\r\n\r\n<p>one</p>"), "{response}");
    // The folder's own address is the page, which is what a client opens.
    let (status, response) = http_get(&addr, &folder, &cookie).await;
    assert_eq!(status, 200);
    assert!(response.ends_with("\r\n\r\n<p>one</p>"), "{response}");
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    assert_eq!(http_get(&addr, &page, &bearer).await.0, 200);
    assert_eq!(http_get(&addr, &page, "").await.0, 401, "no token");
    // A video player loads its file in byte ranges: each range gets only its bytes, never the
    // whole file again.
    let (status, response) = http_get(&addr, &page, &format!("{cookie}Range: bytes=3-5\r\n")).await;
    assert_eq!(status, 206, "{response}");
    assert!(response.contains("content-range: bytes 3-5/10\r\n"), "{response}");
    assert!(response.ends_with("\r\n\r\none"), "{response}");
    let (status, response) = http_get(&addr, &page, &format!("{cookie}Range: bytes=50-\r\n")).await;
    assert_eq!(status, 416, "a range past the end: {response}");
    // A file is kept by the web view but asked for again on every use, and the copy it holds is
    // answered 304 with no body while the file is unchanged.
    let (_, response) = http_get(&addr, &page, &cookie).await;
    assert!(response.contains("accept-ranges: bytes\r\n"), "{response}");
    assert!(response.contains("cache-control: no-cache\r\n"), "{response}");
    let tag = response
        .lines()
        .find_map(|l| l.strip_prefix("etag: "))
        .expect("an etag")
        .to_string();
    let held = format!("{cookie}If-None-Match: {tag}\r\n");
    let (status, response) = http_get(&addr, &page, &held).await;
    assert_eq!(status, 304, "{response}");
    assert!(response.ends_with("\r\n\r\n"), "no body: {response}");
    let (status, _) = http_get(&addr, &page, &format!("{cookie}If-None-Match: \"other\"\r\n")).await;
    assert_eq!(status, 200, "another version");
    // A range of an older version is answered with the whole file.
    let stale = format!("{cookie}Range: bytes=3-5\r\nIf-Range: \"other\"\r\n");
    let (status, response) = http_get(&addr, &page, &stale).await;
    assert_eq!(status, 200, "{response}");
    assert!(response.ends_with("\r\n\r\n<p>one</p>"), "{response}");
    let fresh = format!("{cookie}Range: bytes=3-5\r\nIf-Range: {tag}\r\n");
    assert_eq!(http_get(&addr, &page, &fresh).await.0, 206);
    let refusals = [
        (
            format!("/artifacts/{pane}/../../etc/hosts"),
            "no path out of the folder",
        ),
        (format!("/artifacts/{pane}/.env"), "no hidden file"),
    ];
    for (target, why) in refusals {
        assert_eq!(http_get(&addr, &target, &cookie).await.0, 404, "{why}");
    }
    let foreign = format!("{cookie}Origin: http://evil.example\r\n");
    assert_eq!(
        http_get(&addr, &page, &foreign).await.0,
        403,
        "another site's page"
    );

    // Opening the pane made it a data directory of its own, under the instance directory rather
    // than inside the artifact or anywhere in the project's tree. Nothing in the daemon writes
    // there yet, so a file put there by hand is what the pane serves under `data/`.
    let data = inst.join("panes").join(&pane);
    assert!(data.is_dir(), "{} was not made", data.display());
    // Listening before the first change to the pane's folders, so each reload below is matched to
    // the one change made before it, however late its file event lands.
    let mut watcher = connect(&url).await;
    std::fs::write(data.join("rows.json"), "{\"n\":1}").unwrap();
    loop {
        if let ServerMsg::PaneReload { pane: changed, .. } = recv(&mut watcher).await {
            assert_eq!(changed, pane);
            break;
        }
    }
    std::fs::write(data.join(".env"), "SECRET=1").unwrap();
    let rows = format!("/artifacts/{pane}/data/rows.json");
    let (status, response) = http_get(&addr, &rows, &cookie).await;
    assert_eq!(status, 200);
    assert!(
        response.contains("content-type: application/json"),
        "{response}"
    );
    assert!(response.ends_with("\r\n\r\n{\"n\":1}"), "{response}");
    // The prefix dispatches before any path is resolved, so an artifact's own `data/` — which the
    // entry reader reports as a problem — can never be reached.
    std::fs::create_dir(site.join("data")).unwrap();
    std::fs::write(site.join("data/rows.json"), "the artifact's own").unwrap();
    let (status, response) = http_get(&addr, &rows, &cookie).await;
    assert_eq!(status, 200);
    assert!(
        response.ends_with("\r\n\r\n{\"n\":1}"),
        "the pane's own file, not the artifact's: {response}"
    );
    // The data directory is a root like the artifact's folder, held to the same refusals by the
    // same resolver.
    let refusals = [
        (
            format!("/artifacts/{pane}/data/../../etc/passwd"),
            "no path out of the data directory",
        ),
        (
            format!("/artifacts/{pane}/data//etc/passwd"),
            "no absolute path",
        ),
        (format!("/artifacts/{pane}/data/.env"), "no hidden file"),
    ];
    for (target, why) in refusals {
        assert_eq!(http_get(&addr, &target, &cookie).await.0, 404, "{why}");
    }

    tokio::time::sleep(Duration::from_millis(300)).await;
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(50), watcher.next()).await {}
    std::fs::write(site.join("index.html"), "<p>two</p>").unwrap();
    loop {
        if let ServerMsg::PaneReload { pane: changed, .. } = recv(&mut watcher).await {
            assert_eq!(changed, pane);
            break;
        }
    }
    // A change in the pane's own data directory reloads the page the same way.
    tokio::time::sleep(Duration::from_millis(300)).await;
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(50), watcher.next()).await {}
    std::fs::write(data.join("rows.json"), "{\"n\":2}").unwrap();
    loop {
        if let ServerMsg::PaneReload { pane: changed, .. } = recv(&mut watcher).await {
            assert_eq!(changed, pane);
            break;
        }
    }
    // A refresh writing through a temporary file renamed onto the name reloads for new bytes; one
    // that writes the same bytes again, straight or that way, reloads nothing.
    let through_tmp = |body: &str| {
        std::fs::write(data.join("rows.json.tmp"), body).unwrap();
        std::fs::rename(data.join("rows.json.tmp"), data.join("rows.json")).unwrap();
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(50), watcher.next()).await {}
    through_tmp("{\"n\":3}");
    loop {
        if let ServerMsg::PaneReload { pane: changed, .. } = recv(&mut watcher).await {
            assert_eq!(changed, pane);
            break;
        }
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(50), watcher.next()).await {}
    std::fs::write(data.join("rows.json"), "{\"n\":3}").unwrap();
    through_tmp("{\"n\":3}");
    std::fs::write(site.join("index.html"), "<p>two</p>").unwrap();
    let quiet = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let ServerMsg::PaneReload { pane: changed, .. } = recv(&mut watcher).await {
                break changed;
            }
        }
    })
    .await;
    assert!(quiet.is_err(), "the same bytes reloaded the page: {quiet:?}");
    std::fs::write(data.join("rows.json"), "{\"n\":4}").unwrap();
    loop {
        if let ServerMsg::PaneReload { pane: changed, .. } = recv(&mut watcher).await {
            assert_eq!(changed, pane);
            break;
        }
    }

    // One machine artifact — one folder, reachable from every space — open in two projects has two
    // data directories, and neither pane serves the other's files.
    let viewer = inst.join("artifacts/viewer");
    std::fs::create_dir_all(&viewer).unwrap();
    std::fs::write(viewer.join("index.html"), "<p>viewer</p>").unwrap();
    register(
        &inst,
        "viewer",
        std::path::Path::new("artifacts/viewer"),
        "",
    );
    let other = dir.join("other");
    std::fs::create_dir_all(&other).unwrap();
    created(&mut ws, new_space(&other.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let second = first_pane(&spaces[1].root);
    for (pane, body) in [
        (&pane, "{\"of\":\"first\"}"),
        (&second, "{\"of\":\"second\"}"),
    ] {
        ok(
            &mut ws,
            ClientMsg::PaneSetKind {
                files: None,
                home: None,
                req: Some(12),
                pane: pane.clone(),
                kind: NewPaneKind::Web,
                artifact: Some("viewer".into()),
                scope: Some(ArtifactScope::Machine),
                url: None,
                plugin: None,
            },
        )
        .await;
        std::fs::write(inst.join("panes").join(pane).join("rows.json"), body).unwrap();
    }
    for (pane, body) in [(&pane, "first"), (&second, "second")] {
        let (status, response) =
            http_get(&addr, &format!("/artifacts/{pane}/data/rows.json"), &cookie).await;
        assert_eq!(status, 200);
        assert!(
            response.ends_with(&format!("\r\n\r\n{{\"of\":\"{body}\"}}")),
            "{pane} served the other pane's data: {response}"
        );
    }
    // Closing a pane takes its data directory with it, so nothing a refresh wrote is inherited.
    let gone = inst.join("panes").join(&second);
    ok(
        &mut ws,
        ClientMsg::PaneClose {
            req: Some(13),
            pane: second.clone(),
            force: false,
        },
    )
    .await;
    assert!(!gone.exists(), "{} outlived its pane", gone.display());
    assert!(
        inst.join("panes").join(&pane).is_dir(),
        "the other pane's data directory went with it"
    );
    common::remove(&dir);
}

/// An entry can name a page anywhere on the machine — a folder whose page is `index.html`, or one
/// HTML file — and the pane serves the folder that page really sits in and nothing outside it: not
/// a `..`, not a hidden file, not a link inside the folder pointing out (ADR-0003).
#[tokio::test(flavor = "multi_thread")]
async fn an_entry_serves_a_page_from_anywhere_and_nothing_outside_its_folder() {
    let base = std::env::temp_dir().join(format!("wheel-anywhere-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    // A course kept in a repo of its own, outside the project and outside every Wheel directory.
    let course = base.join("learn/course");
    std::fs::create_dir_all(course.join("lessons")).unwrap();
    std::fs::create_dir_all(course.join(".git")).unwrap();
    std::fs::write(course.join("index.html"), "<p>course</p>").unwrap();
    std::fs::write(course.join("sheet.html"), "<p>sheet</p>").unwrap();
    std::fs::write(course.join("lessons/one.html"), "<p>lesson one</p>").unwrap();
    std::fs::write(course.join(".git/config"), "secret").unwrap();
    std::fs::write(base.join("learn/beside.txt"), "beside").unwrap();
    std::os::unix::fs::symlink(base.join("learn/beside.txt"), course.join("out.txt")).unwrap();
    let proj = base.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    // One entry names the folder by a path relative to the project's wheel.toml, one names a file.
    register(&proj, "course", std::path::Path::new("../learn/course"), "");
    register(&proj, "sheet", &course.join("sheet.html"), "");
    let inst = base.join("inst");
    std::fs::create_dir_all(&inst).unwrap();
    let (url, _) = start_daemon(Some(inst.join("spaces.json"))).await;
    let addr = url
        .trim_start_matches("ws://")
        .split('/')
        .next()
        .unwrap()
        .to_string();
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&proj.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    let show = |name: &str| ClientMsg::PaneSetKind {
        files: None,
        home: None,
        req: Some(10),
        pane: pane.clone(),
        kind: NewPaneKind::Web,
        artifact: Some(name.into()),
        scope: None,
        url: None,
        plugin: None,
    };
    let cookie = format!("Cookie: wheel_token={TOKEN}\r\n");
    let get = |path: &str| format!("/artifacts/{pane}/{path}");

    ok(&mut ws, show("course")).await;
    let shown = artifact(
        &mut ws,
        ClientMsg::ArtifactShow {
            req: Some(11),
            name: "course".into(),
            scope: None,
            space: None, pane: None,
        },
    )
    .await;
    assert_eq!(
        (shown.dir.as_str(), shown.page.as_deref()),
        (
            &*course.canonicalize().unwrap().to_string_lossy(),
            Some("index.html")
        )
    );
    for (path, body) in [
        ("", "<p>course</p>"),
        ("lessons/one.html", "<p>lesson one</p>"),
        ("sheet.html", "<p>sheet</p>"),
    ] {
        let (status, response) = http_get(&addr, &get(path), &cookie).await;
        assert_eq!(status, 200, "{path}: {response}");
        assert!(response.ends_with(body), "{path}: {response}");
    }
    for (path, why) in [
        ("../beside.txt", "no path out of the folder"),
        (
            "lessons/../../beside.txt",
            "no path out through a subfolder",
        ),
        ("out.txt", "no link inside the folder pointing out"),
        (".git/config", "no hidden file"),
    ] {
        assert_eq!(http_get(&addr, &get(path), &cookie).await.0, 404, "{why}");
    }

    // An entry naming one file: the folder's address is that page, and its folder is the root.
    ok(&mut ws, show("sheet")).await;
    let (status, response) = http_get(&addr, &get(""), &cookie).await;
    assert_eq!(status, 200, "{response}");
    assert!(response.ends_with("<p>sheet</p>"), "{response}");
    assert_eq!(
        http_get(&addr, &get("lessons/one.html"), &cookie).await.0,
        200
    );
    // Nothing was written into the course's folder.
    let mut names: Vec<_> = std::fs::read_dir(&course)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [".git", "index.html", "lessons", "out.txt", "sheet.html"]
    );
    common::remove(&base);
}

/// A page that already exists is registered where it is: `artifact add` writes its entry and
/// nothing in its folder, refuses a path with no page, and `artifact remove` deletes the entry and
/// leaves the files.
#[tokio::test(flavor = "multi_thread")]
async fn an_existing_page_is_registered_and_removed_without_touching_it() {
    let base = std::env::temp_dir().join(format!("wheel-add-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let course = base.join("learn/course");
    std::fs::create_dir_all(&course).unwrap();
    std::fs::write(course.join("index.html"), "<p>course</p>").unwrap();
    std::fs::write(course.join("sheet.html"), "<p>sheet</p>").unwrap();
    std::fs::write(course.join("notes.txt"), "notes").unwrap();
    let proj = base.join("proj");
    std::fs::create_dir_all(proj.join("site")).unwrap();
    std::fs::write(proj.join("site/index.html"), "<p>site</p>").unwrap();
    let inst = base.join("inst");
    std::fs::create_dir_all(&inst).unwrap();
    // The machine file already holds a setting, which an artifact write and removal both keep.
    std::fs::write(
        inst.join("wheel.toml"),
        "[browser]\nhomepage = \"about:blank\"\n",
    )
    .unwrap();
    let (url, _) = start_daemon(Some(inst.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&proj.to_string_lossy())).await;
    let add = |path: &std::path::Path, scope: Option<ArtifactScope>| ClientMsg::ArtifactAdd {
        req: Some(30),
        path: path.display().to_string(),
        name: None,
        scope,
        space: None, pane: None,
        title: None,
        description: None,
        command: None,
        every: None,
    };
    let entries = |file: &std::path::Path| -> toml::Table {
        std::fs::read_to_string(file).unwrap().parse().unwrap()
    };
    let listing = |dir: &std::path::Path| {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };

    // A folder outside the project: named after itself, written absolutely, its files untouched.
    let added = artifact(&mut ws, add(&course, None)).await;
    assert_eq!(
        (added.scope, added.name.as_str(), added.dir.as_str()),
        (ArtifactScope::Project, "course", &*course.to_string_lossy())
    );
    assert!(added.problems.is_empty(), "{added:?}");
    let written = entries(&proj.join("wheel.toml"));
    assert_eq!(
        written["artifacts"]["course"]["path"].as_str(),
        Some(&*course.to_string_lossy())
    );
    assert_eq!(listing(&course), ["index.html", "notes.txt", "sheet.html"]);
    // A folder inside the project is written relative to its wheel.toml.
    let site = artifact(&mut ws, add(&proj.join("site"), None)).await;
    assert_eq!(site.name, "site");
    assert_eq!(
        entries(&proj.join("wheel.toml"))["artifacts"]["site"]["path"].as_str(),
        Some("site")
    );

    // Refused, each leaving the file as it was: the same name again, a path with no page, a file
    // that is not HTML, a relative path, and an interval with nothing to run.
    let before = std::fs::read_to_string(proj.join("wheel.toml")).unwrap();
    let declaring =
        |title: Option<&str>, command: Option<&str>, every: Option<u64>| ClientMsg::ArtifactAdd {
            req: Some(33),
            path: course.join("sheet.html").display().to_string(),
            name: None,
            scope: None,
            space: None, pane: None,
            title: title.map(str::to_string),
            description: None,
            command: command.map(str::to_string),
            every,
        };
    for (msg, says) in [
        (add(&course, None), "already"),
        (
            declaring(None, None, Some(5)),
            "no command says what to run",
        ),
        (
            declaring(None, Some("true"), Some(0)),
            "not a positive whole number",
        ),
        (
            declaring(None, Some("true"), Some(u64::MAX)),
            "not a positive whole number",
        ),
        (declaring(Some("  "), None, None), "title is empty"),
        (declaring(None, Some(" "), None), "command is empty"),
        (
            add(
                &std::path::PathBuf::from(format!("{} ", course.display())),
                None,
            ),
            "begins or ends with a space",
        ),
        (add(&base.join("missing"), None), "nothing at"),
        (add(&course.join("notes.txt"), None), "is not an HTML file"),
        (
            add(std::path::Path::new("learn/course"), None),
            "not an absolute path",
        ),
        (add(&base.join("learn"), None), "no index.html"),
    ] {
        let msg = aimed(&mut ws, msg).await;
        match call(&mut ws, msg).await {
            ServerMsg::Error { message, .. } => assert!(message.contains(says), "{message}"),
            other => panic!("{says}: expected a refusal, got {other:?}"),
        }
    }
    assert_eq!(
        std::fs::read_to_string(proj.join("wheel.toml")).unwrap(),
        before
    );
    // A refused add touches neither registry.
    assert!(!std::fs::read_to_string(inst.join("wheel.toml"))
        .unwrap()
        .contains("artifacts"));

    // One file, machine-wide, with the rest of its definition: named after the file.
    let sheet = artifact(
        &mut ws,
        ClientMsg::ArtifactAdd {
            req: Some(31),
            path: course.join("sheet.html").display().to_string(),
            name: None,
            scope: Some(ArtifactScope::Machine),
            space: None, pane: None,
            title: Some("Interview sheet".into()),
            description: Some("  The interview sheet a candidate fills in.  ".into()),
            command: Some("true".into()),
            every: Some(30),
        },
    )
    .await;
    assert_eq!(
        (
            sheet.name.as_str(),
            sheet.title.as_str(),
            sheet.page.as_deref()
        ),
        ("sheet", "Interview sheet", Some("sheet.html"))
    );
    assert_eq!(
        (sheet.command.as_deref(), sheet.every),
        (Some("true"), Some(30))
    );
    assert_eq!(
        sheet.description.as_deref(),
        Some("The interview sheet a candidate fills in.")
    );
    assert_eq!(site.description, None);
    let mut described = make("described", None);
    if let ClientMsg::ArtifactNew { description, .. } = &mut described {
        *description = Some("Shows the build.".into());
    }
    let described = artifact(&mut ws, described).await;
    assert_eq!(described.description.as_deref(), Some("Shows the build."));
    let machine = entries(&inst.join("wheel.toml"));
    assert_eq!(machine["browser"]["homepage"].as_str(), Some("about:blank"));
    assert_eq!(
        machine["artifacts"]["sheet"]["every"].as_integer(),
        Some(30)
    );

    // Removing deletes the entry and nothing else: the folder stays, the name no longer resolves,
    // and a table the removal empties goes with it while the setting beside it stays.
    let remove = |name: &str| ClientMsg::ArtifactRemove {
        req: Some(32),
        name: name.into(),
        scope: None,
        space: None, pane: None,
    };
    // Every connection is told the entry is gone, with the space directory a client needs to name
    // the browser storage the page kept.
    let mut watcher = connect(&url).await;
    let was = artifact(&mut ws, remove("course")).await;
    loop {
        if let ServerMsg::ArtifactGone { scope, name, cwd } = recv(&mut watcher).await {
            assert_eq!(
                (scope, name.as_str(), cwd.as_deref()),
                (
                    ArtifactScope::Project,
                    "course",
                    Some(&*proj.to_string_lossy())
                )
            );
            break;
        }
    }
    assert_eq!(was.dir, course.to_string_lossy());
    assert_eq!(listing(&course), ["index.html", "notes.txt", "sheet.html"]);
    assert!(entries(&proj.join("wheel.toml"))["artifacts"]
        .get("course")
        .is_none());
    assert!(matches!(
        call(&mut ws, show("course", None)).await,
        ServerMsg::Error { .. }
    ));
    let before = std::fs::read_to_string(proj.join("wheel.toml")).unwrap();
    assert!(matches!(
        call(&mut ws, remove("course")).await,
        ServerMsg::Error { .. }
    ));
    // Pinned to a scope that lacks it, the name is refused and the file is left as it was.
    let pinned = ClientMsg::ArtifactRemove {
        req: Some(34),
        name: "site".into(),
        scope: Some(ArtifactScope::Machine),
        space: None, pane: None,
    };
    assert!(matches!(
        call(&mut ws, pinned).await,
        ServerMsg::Error { .. }
    ));
    assert_eq!(
        std::fs::read_to_string(proj.join("wheel.toml")).unwrap(),
        before
    );
    artifact(&mut ws, remove("sheet")).await;
    let machine = entries(&inst.join("wheel.toml"));
    assert!(machine.get("artifacts").is_none(), "{machine:?}");
    assert_eq!(machine["browser"]["homepage"].as_str(), Some("about:blank"));
    common::remove(&base);
}

/// The record a request about one artifact replies with.
/// `msg` aimed at `space` when it names none: the daemon has no active space to default to.
fn in_space(msg: ClientMsg, space: &str) -> ClientMsg {
    let mut value = serde_json::to_value(&msg).unwrap();
    if value.get("space").is_none_or(|s| s.is_null()) {
        value["space"] = space.into();
    }
    serde_json::from_value(value).unwrap()
}

/// `msg` aimed at the first space when it names none.
async fn aimed(ws: &mut Ws, msg: ClientMsg) -> ClientMsg {
    let (spaces, _) = layout(ws).await;
    in_space(msg, &spaces[0].id)
}

/// The record a request about one artifact replies with, aimed at the first space.
async fn artifact(ws: &mut Ws, msg: ClientMsg) -> wheel_proto::ArtifactInfo {
    let (spaces, _) = layout(ws).await;
    let msg = in_space(msg, &spaces[0].id);
    match call(ws, msg).await {
        ServerMsg::Artifact { artifact, .. } => artifact,
        other => panic!("expected artifact, got {other:?}"),
    }
}

fn make(name: &str, scope: Option<ArtifactScope>) -> ClientMsg {
    ClientMsg::ArtifactNew {
        renderer: None,
        files: vec![],
        reply_to: None,
        webhook: None,
        description: None,
        url: None,
        ends_with_pane: None,
        expires_in: None,
        req: Some(20),
        name: name.into(),
        scope,
        space: None, pane: None,
        path: None,
        by: None,
    }
}

fn show(name: &str, scope: Option<ArtifactScope>) -> ClientMsg {
    ClientMsg::ArtifactShow {
        req: Some(21),
        name: name.into(),
        scope,
        space: None, pane: None,
    }
}

/// Every artifact a space has is offered to a pane, and the registries are the scopes: a `machine`
/// artifact is offered in every space, a `project` one only in its own project. An entry carries no
/// `pane` key, and one written before that still says `pane = true` lists with the problem any
/// unknown key has.
#[tokio::test(flavor = "multi_thread")]
async fn every_artifact_is_offered_to_a_pane() {
    let base = std::env::temp_dir().join(format!("wheel-pane-offer-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let (one, two) = (base.join("one"), base.join("two"));
    std::fs::create_dir_all(&one).unwrap();
    std::fs::create_dir_all(&two).unwrap();
    let state_file = base.join("spaces.json");
    let (url, _) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&one.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let first = spaces[0].id.clone();

    artifact(&mut ws, make("scratch", None)).await;
    artifact(&mut ws, make("dash", None)).await;
    let written = std::fs::read_to_string(one.join("wheel.toml")).unwrap();
    assert!(!written.contains("pane"), "no entry writes a pane key:\n{written}");

    // A machine-wide artifact and a second project with one of its own.
    artifact(&mut ws, make("viewer", Some(ArtifactScope::Machine))).await;
    created(&mut ws, new_space(&two.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let second = spaces
        .iter()
        .find(|s| s.first_cwd().is_some_and(|c| c.ends_with("two")))
        .expect("the second space")
        .id
        .clone();
    let mut in_second = make("other", Some(ArtifactScope::Project));
    if let ClientMsg::ArtifactNew { space, pane: None, .. } = &mut in_second {
        *space = Some(second.clone());
    }
    artifact(&mut ws, in_second).await;

    // What each space is offered: all of its own artifacts and the machine-wide ones, never another
    // project's.
    let offered = |all: Vec<wheel_proto::ArtifactInfo>| {
        all.iter()
            .map(|a| format!("{} {}", a.scope.name(), a.name))
            .collect::<Vec<_>>()
    };
    let (all, _) = artifacts_of(&mut ws, Some(&first)).await;
    assert_eq!(offered(all), ["project dash", "project scratch", "machine viewer"]);
    let (all, _) = artifacts_of(&mut ws, Some(&second)).await;
    assert_eq!(offered(all), ["project other", "machine viewer"]);

    // A field wheeld does not know is ignored, so a client that still sends one lists everything.
    let older = serde_json::json!({"op": "artifact_ls", "req": 27, "space": first, "offered": true});
    match call_json(&mut ws, older).await {
        ServerMsg::Artifacts { artifacts, .. } => {
            assert_eq!(offered(artifacts), ["project dash", "project scratch", "machine viewer"])
        }
        other => panic!("expected artifacts, got {other:?}"),
    }

    // An entry written before that says `pane = true` still lists and opens, with the problem any
    // key nothing reads has.
    register(
        &one,
        "scratch",
        std::path::Path::new(".wheel/artifacts/scratch"),
        "title = \"Scratch\"\npane = true\n",
    );
    let in_first = ClientMsg::ArtifactShow {
        req: Some(24),
        name: "scratch".into(),
        scope: None,
        space: Some(first.clone()), pane: None,
    };
    let shown = artifact(&mut ws, in_first).await;
    assert_eq!(shown.problems, ["unknown key pane, which nothing reads"], "{shown:?}");
    let (all, _) = artifacts_of(&mut ws, Some(&first)).await;
    assert_eq!(offered(all), ["project dash", "project scratch", "machine viewer"]);

    // `resolves` answers what a bare name means: a project artifact shadows a machine one of the
    // same name, and both are listed.
    let mut shadowing = make("viewer", Some(ArtifactScope::Project));
    if let ClientMsg::ArtifactNew { space, pane: None, .. } = &mut shadowing {
        *space = Some(first.clone());
    }
    artifact(&mut ws, shadowing).await;
    let (all, resolves) = artifacts_of(&mut ws, Some(&first)).await;
    assert_eq!(resolves.get("viewer"), Some(&ArtifactScope::Project));
    assert_eq!(
        offered(all),
        ["project dash", "project scratch", "project viewer", "machine viewer"]
    );
    common::remove(&base);
}

/// Every artifact as the daemon lists them for `space`.
async fn artifacts_of(
    ws: &mut Ws,
    space: Option<&str>,
) -> (
    Vec<wheel_proto::ArtifactInfo>,
    std::collections::BTreeMap<String, ArtifactScope>,
) {
    let msg = ClientMsg::ArtifactLs {
        req: Some(23),
        space: space.map(str::to_string), pane: None, dir: None,
    };
    match call(ws, msg).await {
        ServerMsg::Artifacts {
            artifacts,
            resolves,
            ..
        } => (artifacts, resolves),
        other => panic!("expected artifacts, got {other:?}"),
    }
}

/// An artifact's entry in a `wheel.toml` is its whole definition: the daemon makes the folder, the
/// page and the entry, reads them back with every problem it finds, and puts nothing about any of
/// it in the saved state file.
#[tokio::test(flavor = "multi_thread")]
async fn artifacts_are_made_listed_and_shown_from_their_entries() {
    let base = std::env::temp_dir().join(format!("wheel-artifact-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let proj = base.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    let state_file = base.join("spaces.json");
    let (url, _) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;

    // Every scope's root is a space's directory or the instance's, so a run with no space at all
    // is refused rather than resolved against nothing.
    assert!(matches!(
        call(
            &mut ws,
            ClientMsg::ArtifactLs {
                req: Some(19),
                space: None, pane: None, dir: None,
            }
        )
        .await,
        ServerMsg::Error { .. }
    ));
    created(&mut ws, new_space(&proj.to_string_lossy())).await;

    // A new artifact: the folder, a page, an entry titled after it, and nothing wrong with it.
    let made = artifact(&mut ws, make("dash", None)).await;
    assert_eq!(
        made.scope,
        ArtifactScope::Project,
        "project is the default scope"
    );
    assert_eq!(
        made.dir,
        proj.join(".wheel/artifacts/dash").to_string_lossy()
    );
    assert_eq!((made.title.as_str(), made.problems.len()), ("dash", 0));
    assert_eq!(
        (made.entry.as_str(), made.page.as_deref()),
        (
            &*proj.join("wheel.toml").to_string_lossy(),
            Some("index.html")
        )
    );
    // The entry names the folder relative to the file, so a project that commits both works in
    // every clone, and nothing but the page is written beside it.
    let written: toml::Table = std::fs::read_to_string(proj.join("wheel.toml"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        written["artifacts"]["dash"]["path"].as_str(),
        Some(".wheel/artifacts/dash")
    );
    assert_eq!(written["artifacts"]["dash"]["title"].as_str(), Some("dash"));
    assert_eq!(
        std::fs::read_dir(proj.join(".wheel/artifacts/dash"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect::<Vec<_>>(),
        ["index.html"]
    );
    // A folder anywhere: given as an absolute path, it is made there and named absolutely; a
    // relative path is refused, since the daemon's directory is not the caller's.
    let elsewhere = base.join("elsewhere/course");
    let anywhere = artifact(
        &mut ws,
        ClientMsg::ArtifactNew {
            renderer: None,
            files: vec![],
            reply_to: None,
            webhook: None,
            description: None,
            url: None,
            ends_with_pane: None,
            expires_in: None,
            req: Some(27),
            name: "course".into(),
            scope: None,
            space: None, pane: None,
            path: Some(elsewhere.display().to_string()),
            by: None,
        },
    )
    .await;
    assert_eq!(anywhere.dir, elsewhere.to_string_lossy());
    assert!(elsewhere.join("index.html").is_file());
    let written: toml::Table = std::fs::read_to_string(proj.join("wheel.toml"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        written["artifacts"]["course"]["path"].as_str(),
        Some(&*elsewhere.to_string_lossy())
    );
    let relative = ClientMsg::ArtifactNew {
        renderer: None,
        files: vec![],
        reply_to: None,
        webhook: None,
        description: None,
        url: None,
        ends_with_pane: None,
        expires_in: None,
        req: Some(28),
        name: "rel".into(),
        scope: None,
        space: None, pane: None,
        path: Some("rel".into()),
        by: None,
    };
    assert!(matches!(
        call(&mut ws, relative).await,
        ServerMsg::Error { .. }
    ));
    // A failed new --path leaves no folder it made: `deep/..` is made as a parent, then the claim
    // on the folder itself fails because it resolves to an existing one.
    let fresh = base.join("fresh");
    match call(
        &mut ws,
        ClientMsg::ArtifactNew {
            renderer: None,
            files: vec![],
            reply_to: None,
            webhook: None,
            description: None,
            url: None,
            ends_with_pane: None,
            expires_in: None,
            req: Some(29),
            name: "ghost".into(),
            scope: None,
            space: None,
            pane: None,
            path: Some(format!("{}/a/b/..", fresh.display())),
            by: None,
        },
    )
    .await
    {
        ServerMsg::Error { .. } => {}
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(!fresh.exists(), "{} was left behind", fresh.display());
    // A `..` after a folder not yet made reaches one that exists: it stays.
    let kept = base.join("kept");
    std::fs::create_dir(&kept).unwrap();
    let _ = call(
        &mut ws,
        ClientMsg::ArtifactNew {
            renderer: None,
            files: vec![],
            reply_to: None,
            webhook: None,
            description: None,
            url: None,
            ends_with_pane: None,
            expires_in: None,
            req: Some(30),
            name: "ghost".into(),
            scope: None,
            space: None,
            pane: None,
            path: Some(format!("{}/gone/../kept/..", base.display())),
            by: None,
        },
    )
    .await;
    assert!(kept.is_dir() && !base.join("gone").exists());
    // Nothing an artifact holds is overwritten, and a name no reference can hold never reaches disk.
    assert!(matches!(
        call(&mut ws, make("dash", None)).await,
        ServerMsg::Error { .. }
    ));
    for bad in ["a/b", "..", ".env", "", "/etc"] {
        match call(&mut ws, make(bad, Some(ArtifactScope::Project))).await {
            ServerMsg::Error { .. } => {}
            other => panic!("{bad:?} is not an artifact name, got {other:?}"),
        }
    }

    // A machine artifact's folder is under the instance directory, outside every space.
    let machine = artifact(&mut ws, make("viewer", Some(ArtifactScope::Machine))).await;
    assert_eq!(machine.dir, base.join("artifacts/viewer").to_string_lossy());
    let dash = artifact(&mut ws, make("dash", Some(ArtifactScope::Machine))).await;
    assert_eq!(dash.dir, base.join("artifacts/dash").to_string_lossy());

    // An entry's problems are part of the record, so a bad artifact is never only a log line.
    let broken = proj.join(".wheel/artifacts/broken");
    std::fs::create_dir_all(broken.join("data")).unwrap();
    register(
        &proj,
        "broken",
        std::path::Path::new(".wheel/artifacts/broken"),
        "colour = 1\nevery = 2\n",
    );
    let shown = artifact(&mut ws, show("broken", None)).await;
    assert_eq!(shown.every, Some(2));
    assert_eq!(shown.title, "broken", "an entry with no title");
    for want in [
        "unknown key colour",
        "no command says what to run",
        "no index.html",
        "data/ is reserved",
    ] {
        assert!(
            shown.problems.iter().any(|p| p.contains(want)),
            "{want:?} in {:?}",
            shown.problems
        );
    }

    // Every artifact of every scope, in the order a bare name resolves in.
    let ls = aimed(
        &mut ws,
        ClientMsg::ArtifactLs {
            req: Some(22),
            space: None, pane: None, dir: None,
        },
    )
    .await;
    let ServerMsg::Artifacts {
        artifacts,
        resolves,
        ..
    } = call(&mut ws, ls).await
    else {
        panic!("expected artifacts")
    };
    assert_eq!(
        artifacts
            .iter()
            .map(|a| (a.scope.name(), a.name.as_str()))
            .collect::<Vec<_>>(),
        [
            ("project", "broken"),
            ("project", "course"),
            ("project", "dash"),
            ("machine", "dash"),
            ("machine", "viewer"),
        ]
    );
    assert_eq!(
        resolves
            .iter()
            .map(|(name, scope)| (name.as_str(), scope.name()))
            .collect::<Vec<_>>(),
        [
            ("broken", "project"),
            ("course", "project"),
            ("dash", "project"),
            ("viewer", "machine"),
        ]
    );

    // A bare name takes the scope that won; a pinned one takes its own root, and refuses when that
    // root has nothing by that name.
    assert_eq!(
        artifact(&mut ws, show("dash", None)).await.scope,
        ArtifactScope::Project
    );
    assert_eq!(
        artifact(&mut ws, show("dash", Some(ArtifactScope::Machine)))
            .await
            .dir,
        dash.dir
    );
    for (name, scope) in [("nosuch", None), ("viewer", Some(ArtifactScope::Project))] {
        match call(&mut ws, show(name, scope)).await {
            ServerMsg::Error { .. } => {}
            other => panic!("{name} in {scope:?} should not resolve, got {other:?}"),
        }
    }

    // The entry is the whole definition: the saved state file names no artifact, so no rewrite of
    // that file can lose one.
    let saved = std::fs::read_to_string(&state_file).unwrap();
    for name in ["dash", "viewer", "course", "title"] {
        assert!(!saved.contains(name), "{name} is in {saved}");
    }
    common::remove(&base);
}

async fn watches(ws: &mut Ws) -> Vec<wheel_proto::WatchInfo> {
    match call(ws, ClientMsg::Status { req: Some(98) }).await {
        ServerMsg::Status { watches, .. } => watches,
        other => panic!("expected status, got {other:?}"),
    }
}

/// `pane`'s watch of the directory `role` names, from a `status` reply.
fn row(all: &[WatchInfo], pane: &str, role: WatchRole) -> Option<WatchInfo> {
    all.iter()
        .find(|w| w.pane == pane && w.role == role)
        .cloned()
}

/// Poll `status` until `pane`'s watch of `role`'s directory is in the state `want` says, for up to
/// 30s.
async fn watch_until(
    ws: &mut Ws,
    pane: &str,
    role: WatchRole,
    want: impl Fn(Option<&WatchInfo>) -> bool,
) {
    for _ in common::until_hung() {
        let all = watches(ws).await;
        if want(row(&all, pane, role).as_ref()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!(
        "{pane}'s {role:?} watch never got there: {:?}",
        watches(ws).await
    );
}

/// Wait for `pane_reload` of `pane`. How long it takes is not asserted: `recv`'s ceiling already
/// fails a reload that never comes, and any tighter bound measures how busy the machine is.
async fn reloaded(ws: &mut Ws, pane: &str) {
    loop {
        if let ServerMsg::PaneReload { pane: changed, .. } = recv(ws).await {
            if changed == pane {
                return;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_web_pane_watch_follows_its_folder_and_stops_with_the_pane() {
    let base = std::env::temp_dir().join(format!("wheel-watch-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    // `site` is never made up front: a restored pane naming a missing artifact waits for it.
    let repo = base.join(".wheel/artifacts");
    let site = repo.join("site");
    let shown = repo.join("shown");
    // A machine artifact, outside every space, which is the whole point of the scope.
    let viewer = base.join("artifacts/viewer");
    std::fs::create_dir_all(&shown).unwrap();
    std::fs::create_dir_all(&viewer).unwrap();
    // `base` is both the first space's directory and the instance directory, so one `wheel.toml`
    // holds the project's entries and the machine's.
    register(&base, "site", &site, "");
    register(&base, "shown", &shown, "");
    register(&base, "viewer", &viewer, "");
    let state_file = base.join("spaces.json");
    let web = |id: &str, scope: &str, name: &str, cwd: &std::path::Path| serde_json::json!({"node": "pane", "id": id, "kind": "web", "scope": scope, "name": name, "cwd": cwd});
    let saved = serde_json::json!({
        "spaces": [
            {"id": "s1", "name": "one", "focus": "p2",
             "root": {"node": "split", "id": "x5", "axis": "horizontal", "ratio": 0.5,
                      "a": web("p2", "project", "site", &base), "b": web("p3", "project", "shown", &base)}},
            // The same machine artifact in two spaces: one folder, two panes, two data directories.
            {"id": "s4", "name": "two", "focus": "p6", "root": web("p6", "machine", "viewer", &base)},
            // A machine artifact's folder is under the instance directory, outside every pane's folder.
            {"id": "s7", "name": "three", "focus": "p8", "root": web("p8", "machine", "viewer", &shown)},
        ],
        "next_id": 10,
    });
    std::fs::write(&state_file, saved.to_string()).unwrap();

    // Restored with its folder missing, the pane keeps its artifact and waits on the folder above.
    let (url, _) = start_daemon(Some(state_file)).await;
    let mut ws = connect(&url).await;
    let mut events = connect(&url).await;
    let all = watches(&mut ws).await;
    let at = |path: &std::path::Path| Some(path.to_string_lossy().into_owned());
    // Two rows per pane: the artifact's folder, then the pane's own data directory.
    assert_eq!(
        all.iter()
            .map(|w| (&w.pane[..], w.role))
            .collect::<Vec<_>>(),
        [
            ("p2", WatchRole::Artifact),
            ("p2", WatchRole::Data),
            ("p3", WatchRole::Artifact),
            ("p3", WatchRole::Data),
            ("p6", WatchRole::Artifact),
            ("p6", WatchRole::Data),
            ("p8", WatchRole::Artifact),
            ("p8", WatchRole::Data),
        ]
    );
    // Restoring the layout made each pane its data directory, keyed by the pane: p6 and p8 show
    // one machine artifact in two spaces and get one directory each.
    let data = |pane: &str| base.join("panes").join(pane);
    for pane in ["p2", "p3", "p6", "p8"] {
        let dir = data(pane);
        assert!(dir.is_dir(), "{} was not made", dir.display());
        assert_eq!(
            row(&all, pane, WatchRole::Data).unwrap().dir,
            dir.to_string_lossy()
        );
    }
    let (spaces, _) = layout(&mut ws).await;
    assert!(matches!(
        find_kind(&spaces[0].root, "p2"),
        Some(PaneKind::Web { artifact, .. })
            if artifact.scope() == wheel_proto::ArtifactScope::Project && artifact.name() == "site"
    ));
    let p2 = row(&all, "p2", WatchRole::Artifact).unwrap();
    assert_eq!((p2.watching, p2.waiting), (at(&repo), true));
    assert_eq!(p2.dir, site.to_string_lossy());
    let p3 = row(&all, "p3", WatchRole::Artifact).unwrap();
    assert_eq!((p3.watching, p3.waiting), (at(&shown), false));
    // The machine scope resolves under the instance directory, not under any space.
    let p8 = row(&all, "p8", WatchRole::Artifact).unwrap();
    assert_eq!(
        (p8.dir, p8.waiting),
        (viewer.to_string_lossy().into_owned(), false)
    );

    // The folder appearing moves the watch onto it and reloads the page.
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::create_dir(&site).unwrap();
    std::fs::write(site.join("index.html"), "<p>one</p>").unwrap();
    reloaded(&mut events, "p2").await;
    watch_until(&mut ws, "p2", WatchRole::Artifact, |w| {
        w.is_some_and(|w| w.watching == at(&site) && !w.waiting)
    })
    .await;

    // Removed, it waits again; made again, a change inside it reloads.
    std::fs::remove_dir_all(&site).unwrap();
    watch_until(&mut ws, "p2", WatchRole::Artifact, |w| {
        w.is_some_and(|w| w.waiting)
    })
    .await;
    std::fs::create_dir(&site).unwrap();
    watch_until(&mut ws, "p2", WatchRole::Artifact, |w| {
        w.is_some_and(|w| !w.waiting)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(50), events.next()).await {}
    std::fs::write(site.join("index.html"), "<p>two</p>").unwrap();
    reloaded(&mut events, "p2").await;

    // A change in the pane's own data directory sends the same reload.
    std::fs::write(data("p2").join("rows.json"), "{\"n\":1}").unwrap();
    reloaded(&mut events, "p2").await;

    // Both watches stop and the data directory goes when the pane changes kind, closes, or its
    // space closes.
    ok(&mut ws, terminal("p2")).await;
    watch_until(&mut ws, "p2", WatchRole::Artifact, |w| w.is_none()).await;
    watch_until(&mut ws, "p2", WatchRole::Data, |w| w.is_none()).await;
    assert!(
        !data("p2").exists(),
        "{} outlived the artifact the pane showed",
        data("p2").display()
    );
    std::fs::write(data("p2").join("rows.json"), "{\"n\":2}").unwrap_err();
    std::fs::write(site.join("index.html"), "<p>three</p>").unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(200), reloaded(&mut events, "p2"))
            .await
            .is_err(),
        "a pane that is no longer web never reloads"
    );
    ok(
        &mut ws,
        ClientMsg::PaneClose {
            req: Some(3),
            pane: "p3".into(),
            force: false,
        },
    )
    .await;
    watch_until(&mut ws, "p3", WatchRole::Artifact, |w| w.is_none()).await;
    watch_until(&mut ws, "p3", WatchRole::Data, |w| w.is_none()).await;
    assert!(!data("p3").exists());
    ok(
        &mut ws,
        ClientMsg::SpaceClose {
            req: Some(4),
            id: "s4".into(),
            if_empty: false,
        },
    )
    .await;
    ok(
        &mut ws,
        ClientMsg::SpaceClose {
            req: Some(5),
            id: "s7".into(),
            if_empty: false,
        },
    )
    .await;
    assert!(watches(&mut ws).await.is_empty());
    // Closing the two spaces took every pane's data directory with it.
    for pane in ["p6", "p8"] {
        assert!(
            !data(pane).exists(),
            "{} outlived its space",
            data(pane).display()
        );
    }
    common::remove(&base);
}

async fn refreshes(ws: &mut Ws) -> Vec<wheel_proto::RefreshInfo> {
    match call(ws, ClientMsg::Status { req: Some(97) }).await {
        ServerMsg::Status { refreshes, .. } => refreshes,
        other => panic!("expected status, got {other:?}"),
    }
}

/// Poll `status` until `pane`'s runner has made `want` runs, and return its last run.
async fn ran(ws: &mut Ws, pane: &str, want: u64) -> wheel_proto::RunInfo {
    for _ in common::until_hung() {
        let all = refreshes(ws).await;
        match all.iter().find(|r| r.pane == pane) {
            Some(r) if r.runs >= want => return r.last.clone().expect("a finished run"),
            _ => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
    panic!("{pane} never made {want} runs: {:?}", refreshes(ws).await);
}

/// Send a request without waiting for its reply, for a caller that reads what follows itself:
/// `call` skips the broadcasts, so a test watching for one cannot also use it to send.
async fn send_only(ws: &mut Ws, msg: ClientMsg) {
    ws.send(Message::Text(serde_json::to_string(&msg).unwrap().into()))
        .await
        .unwrap();
}

/// Ask for a refresh of `pane` without waiting for the reply.
async fn ask_refresh(ws: &mut Ws, pane: &str) {
    send_only(
        ws,
        ClientMsg::ArtifactRefresh {
            req: Some(80),
            pane: pane.into(),
        },
    )
    .await;
}

/// The `refresh` reply to an earlier `ask_refresh`, or the error that came instead.
async fn refresh_reply(ws: &mut Ws) -> Result<wheel_proto::RefreshInfo, String> {
    loop {
        match recv(ws).await {
            ServerMsg::Refresh { refresh, .. } => return Ok(refresh),
            ServerMsg::Error { message, .. } => return Err(message),
            _ => {}
        }
    }
}

/// A refresh command runs for the pane showing the artifact — on open and on demand — with no
/// request to anyone, writes into the pane's own data directory, and leaves its exit status and the
/// tail of its error output readable.
#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_runs_for_a_pane_without_asking() {
    let base = std::env::temp_dir().join(format!("wheel-refresh-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let dash = base.join(".wheel/artifacts/dash");
    std::fs::create_dir_all(&dash).unwrap();
    std::fs::write(dash.join("index.html"), "<p>dash</p>").unwrap();
    // The command writes only where it is given to, named in its environment, and runs in the
    // space's directory — which is what `pwd` here proves.
    let entry = |command: &str| {
        register(
            &base,
            "dash",
            &dash,
            &format!(
                "title = \"Dash\"\ncommand = {}\n",
                toml::Value::from(command)
            ),
        )
    };
    entry("pwd > \"$WHEEL_DATA_DIR/where\" && printf %s \"$WHEEL_PANE\" > \"$WHEEL_DATA_DIR/rows.json\"");
    let (url, _) = start_daemon(Some(base.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&base.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    let data = instance_dir(Some(&base.join("spaces.json")))
        .join("panes")
        .join(&pane);
    let web = ClientMsg::PaneSetKind {
        files: None,
        home: None,
        req: Some(10),
        pane: pane.clone(),
        kind: NewPaneKind::Web,
        artifact: Some("dash".into()),
        scope: None,
        url: None,
        plugin: None,
    };

    // Opening the pane runs the command.
    ok(&mut ws, web.clone()).await;
    let run = ran(&mut ws, &pane, 1).await;
    assert_eq!((run.exit, run.error.as_deref()), (Some(0), None), "{run:?}");
    assert!(run.ok());
    assert_eq!(
        std::fs::read_to_string(data.join("rows.json")).unwrap(),
        pane,
        "the command wrote the pane's own data directory"
    );
    assert_eq!(
        std::fs::read_to_string(data.join("where"))
            .unwrap()
            .trim()
            .to_string(),
        base.canonicalize().unwrap().to_string_lossy().to_string(),
        "the command ran in the space's directory"
    );
    assert!(
        !dash.join("data").exists(),
        "nothing is written inside the artifact's folder"
    );
    let row = refreshes(&mut ws).await.remove(0);
    assert_eq!(
        (row.pane.as_str(), row.name.as_str()),
        (pane.as_str(), "dash")
    );
    assert_eq!(row.scope, ArtifactScope::Project);
    assert_eq!(
        (row.cwd, row.data_dir),
        (
            base.to_string_lossy().to_string(),
            data.to_string_lossy().to_string()
        )
    );
    assert_eq!(row.every, None);

    ask_refresh(&mut ws, &pane).await;
    let refresh = refresh_reply(&mut ws).await.unwrap();
    assert_eq!(refresh.runs, 2);
    assert!(refresh.last.unwrap().ok());
    assert!(
        !std::fs::read_to_string(base.join("spaces.json"))
            .unwrap()
            .contains("WHEEL_DATA_DIR"),
        "no command is in the saved layout"
    );

    // Editing the command in the entry changes what runs: it is what the entry says now.
    entry("printf 'boom\\n' >&2; exit 3");
    ask_refresh(&mut ws, &pane).await;
    let refresh = refresh_reply(&mut ws).await.unwrap();
    assert_eq!(refresh.command, "printf 'boom\\n' >&2; exit 3");
    let run = refresh.last.unwrap();
    assert_eq!((run.exit, run.error.as_deref()), (Some(3), None));
    assert_eq!(run.stderr_tail, "boom\n");
    assert!(!run.ok(), "a non-zero exit is a failed run");
    // The pane serves its static files throughout: a failed refresh is not a blank pane.
    let addr = url
        .trim_start_matches("ws://")
        .split('/')
        .next()
        .unwrap()
        .to_string();
    let (code, body) = http_get(
        &addr,
        &format!("/artifacts/{pane}/index.html?token={TOKEN}"),
        "",
    )
    .await;
    assert_eq!(code, 303, "{body}");

    // An artifact whose entry declares no command has no runner, and no row to report.
    register(&base, "dash", &dash, "title = \"Dash\"\n");
    ok(&mut ws, web.clone()).await;
    assert!(refreshes(&mut ws).await.is_empty());
    ask_refresh(&mut ws, &pane).await;
    assert!(refresh_reply(&mut ws)
        .await
        .unwrap_err()
        .contains("declares no command"));
    // Nor does a pane showing no artifact at all.
    entry("true");
    ok(&mut ws, web).await;
    assert_eq!(refreshes(&mut ws).await.len(), 1);
    ok(&mut ws, terminal(&pane)).await;
    assert!(
        refreshes(&mut ws).await.is_empty(),
        "the pane stopped showing it"
    );
    common::remove(&base);
}

/// A browser pane carries the page it opens at: the homepage setting or a page a caller gives,
/// read as an address field reads typed text; it comes back on that page after a
/// restart, and refuses anything that is not an `http` or `https` URL. None of the artifact
/// machinery applies to it — no data directory, no watch, no refresh.
#[tokio::test(flavor = "multi_thread")]
async fn a_browser_pane_carries_the_page_it_is_on() {
    let base = std::env::temp_dir().join(format!("wheel-browser-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    // The homepage this project sets, which is what a pane with no URL opens.
    std::fs::write(
        project.join("wheel.toml"),
        "[browser]\nhomepage = \"https://home.example/start\"\n",
    )
    .unwrap();
    let state_file = base.join("spaces.json");
    let (url, serving) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&project.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    let browser = |url: Option<&str>| ClientMsg::PaneSetKind {
        files: None,
        home: None,
        req: Some(20),
        pane: pane.clone(),
        kind: NewPaneKind::Browser,
        artifact: None,
        scope: None,
        url: url.map(str::to_string),
        plugin: None,
    };
    // With no URL, it opens the homepage as that space resolves it.
    ok(&mut ws, browser(None)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(
        kind_of(&spaces[0], &pane),
        Some(PaneKind::Browser {
            url: "https://home.example/start".into(),
            extra: Default::default()
        })
    );
    // None of the artifact machinery is reached: a browser pane is not served by the daemon.
    assert!(
        watches(&mut ws).await.is_empty(),
        "no watch for a browser pane"
    );
    assert!(refreshes(&mut ws).await.is_empty(), "and no refresh");
    assert!(
        !instance_dir(Some(&state_file))
            .join("panes")
            .join(&pane)
            .exists(),
        "no data directory for a browser pane"
    );

    // A URL given at open is used as given.
    ok(&mut ws, browser(Some("https://example.com/two?q=1#x"))).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(
        kind_of(&spaces[0], &pane),
        Some(PaneKind::Browser {
            url: "https://example.com/two?q=1#x".into(),
            extra: Default::default()
        })
    );

    // A file on this machine is a page too.
    ok(&mut ws, browser(Some("file:///Users/me/a%20b.html"))).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(
        browser_url(&spaces[0], &pane),
        "file:///Users/me/a%20b.html"
    );
    // A bare host is read as typed into the address field: https.
    ok(&mut ws, browser(Some("example.com"))).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(browser_url(&spaces[0], &pane), "https://example.com");
    ok(&mut ws, browser(Some("https://example.com/two?q=1#x"))).await;

    // Everything that is not a page a pane may open is refused, and the pane stays where it was.
    for bad in [
        "file://otherhost/etc/passwd",
        "data:text/html,<p>x",
        "javascript:alert(1)",
        "https://",
        "",
    ] {
        assert!(
            matches!(
                call(&mut ws, browser(Some(bad))).await,
                ServerMsg::Error { .. }
            ),
            "opening {bad:?}"
        );
    }
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(
        browser_url(&spaces[0], &pane),
        "https://example.com/two?q=1#x",
        "a refusal leaves the pane on its page"
    );

    // Text typed into the address field is read by the daemon, which moves no pane and saves
    // nothing: the reply names the page, and the asking client goes there itself.
    let typed = |text: &str| ClientMsg::PaneBrowserOpen {
        req: Some(22),
        pane: pane.clone(),
        text: text.to_string(),
        on: None,
    };
    for _ in 0..2 {
        let reply = call(&mut ws, typed("example.com/a b")).await;
        assert!(
            matches!(&reply, ServerMsg::Opened { url, .. } if url == "https://example.com/a%20b"),
            "{reply:?}"
        );
    }
    let ServerMsg::Error { message, .. } = call(&mut ws, typed("mailto:a@b.com")).await else {
        panic!("a scheme a pane does not open is refused");
    };
    assert!(message.contains("mailto:a@b.com"), "{message}");
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(
        browser_url(&spaces[0], &pane),
        "https://example.com/two?q=1#x",
        "typing into the address field moved nothing in the layout"
    );

    // `url` belongs to a browser pane and nothing else; a pane that is not one cannot navigate.
    let msg = ClientMsg::PaneSetKind {
        files: None,
        home: None,
        req: Some(24),
        pane: pane.clone(),
        kind: NewPaneKind::Terminal,
        artifact: None,
        scope: None,
        url: Some("https://example.com".into()),
        plugin: None,
    };
    assert!(
        matches!(call(&mut ws, msg).await, ServerMsg::Error { message, .. } if message.contains("url is only for a browser pane")),
        "a terminal takes no url"
    );
    ok(&mut ws, terminal(&pane)).await;
    assert!(
        matches!(call(&mut ws, typed("example.com")).await, ServerMsg::Error { message, .. } if message.contains("is not a browser pane")),
        "a terminal pane has no address field"
    );

    // A pane that was showing an artifact and becomes a browser gives up everything the artifact
    // had: the watch rows, the data directory, the refresh runner. A pane that was never a web
    // pane would pass those assertions without the drop having happened.
    let artifact = base.join("proj/.wheel/artifacts/dash");
    std::fs::create_dir_all(&artifact).unwrap();
    std::fs::write(artifact.join("index.html"), "<p>dash</p>").unwrap();
    register(&base.join("proj"), "dash", &artifact, "title = \"Dash\"\n");
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(26),
            pane: pane.clone(),
            kind: NewPaneKind::Web,
            artifact: Some("dash".into()),
            scope: None,
            url: None,
            plugin: None,
        },
    )
    .await;
    let data = instance_dir(Some(&state_file)).join("panes").join(&pane);
    assert!(data.is_dir(), "the web pane has its data directory");
    assert_eq!(watches(&mut ws).await.len(), 2, "and both its watches");
    ok(&mut ws, browser(Some("https://after.example"))).await;
    assert!(
        watches(&mut ws).await.is_empty(),
        "the watches went with the artifact"
    );
    assert!(!data.exists(), "and so did the data directory");

    // Unknown fields on a browser pane are kept, like any pane's: a newer build's extra field
    // survives this build reading the layout and writing it back.
    let saved = std::fs::read_to_string(&state_file).unwrap();
    let doctored = saved.replace(
        "\"kind\": \"browser\"",
        "\"kind\": \"browser\",\n        \"zoom\": 1.5",
    );
    assert_ne!(saved, doctored, "the browser pane is in the file");
    std::fs::write(&state_file, &doctored).unwrap();
    // And a page this build would refuse is a pane it cannot draw, not a pane it draws anyway.
    let hostile = base.join("hostile.json");
    std::fs::write(
        &hostile,
        doctored.replace("https://after.example", "javascript:alert(1)"),
    )
    .unwrap();
    serving.abort();
    let (url, hostile_serving) = start_daemon(Some(hostile.clone())).await;
    let mut hs = connect(&url).await;
    let (spaces, _) = layout(&mut hs).await;
    match kind_of(&spaces[0], &pane) {
        Some(PaneKind::Unknown(raw)) => assert_eq!(raw.kind(), "browser"),
        other => panic!("a page it would refuse is not a browser pane it draws: {other:?}"),
    }
    hostile_serving.abort();
    let (url, serving) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(browser_url(&spaces[0], &pane), "https://after.example");
    // The page survives a restart: it is in the layout, and nothing has to be started again for it.
    ok(&mut ws, browser(Some("https://kept.example/page"))).await;
    serving.abort();
    let (url, _) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(
        kind_of(&spaces[0], &pane),
        Some(PaneKind::Browser {
            url: "https://kept.example/page".into(),
            extra: Default::default()
        }),
        "a restored browser pane opens at its page"
    );
    common::remove(&base);
}

/// A browser pane's home is the page its Mac and phone browsers open at, held in the layout as the
/// pane's `url`: the page a pane is opened at, or a `home` given beside it; `pane_home` reads it
/// and sets it, refuses a page a pane may not open and a pane that is no browser, saves it with
/// the layout, and moves no browser: a rendering client gets the new layout and no `inspect_pane`.
#[tokio::test(flavor = "multi_thread")]
async fn a_browser_panes_home_is_opened_at_read_set_refused_and_kept() {
    let base = std::env::temp_dir().join(format!("wheel-home-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let state_file = base.join("spaces.json");
    let (url, serving) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&project.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    let browser = |url: Option<&str>, home: Option<&str>| ClientMsg::PaneSetKind {
        files: None,
        req: Some(60),
        pane: pane.clone(),
        kind: NewPaneKind::Browser,
        artifact: None,
        scope: None,
        url: url.map(str::to_string),
        home: home.map(str::to_string),
        plugin: None,
    };
    let home = |url: Option<&str>| ClientMsg::PaneHome {
        req: Some(61),
        pane: pane.clone(),
        url: url.map(str::to_string),
    };
    let held = |reply: ServerMsg| match reply {
        ServerMsg::PaneHome { url, .. } => url,
        other => panic!("expected pane_home, got {other:?}"),
    };

    // A pane that is no browser pane has no home to read or set.
    for asked in [None, Some("https://a.example")] {
        assert!(
            matches!(call(&mut ws, home(asked)).await, ServerMsg::Error { message, .. } if message.contains("is not a browser pane")),
            "an empty pane has no home: {asked:?}"
        );
    }
    // `home` belongs to a browser pane and nothing else.
    let mut terminal_home = terminal(&pane);
    if let ClientMsg::PaneSetKind { home, .. } = &mut terminal_home {
        *home = Some("https://a.example".into());
    }
    assert!(
        matches!(call(&mut ws, terminal_home).await, ServerMsg::Error { message, .. } if message.contains("home is only for a browser pane")),
    );

    // 1. A new pane at a page has that page as its home.
    ok(&mut ws, browser(Some("https://one.example/start"), None)).await;
    assert_eq!(held(call(&mut ws, home(None)).await), "https://one.example/start");
    // 2. With `home` given, the home is that page, read as an address field reads it.
    ok(&mut ws, browser(Some("https://one.example/start"), Some("two.example"))).await;
    assert_eq!(held(call(&mut ws, home(None)).await), "https://two.example");
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(browser_url(&spaces[0], &pane), "https://two.example");
    // `pane_open` takes the same pair: a new pane at a page, and one with its own home.
    let open = |url: &str, home: Option<&str>| ClientMsg::PaneOpen { reuse: false,
        files: None,
        req: Some(62),
        pane: pane.clone(),
        dir: None,
        url: Some(url.into()),
        home: home.map(str::to_string),
        artifact: None,
        scope: None,
        focus: false,
        site: None,
    };
    let plain = created(&mut ws, open("https://open.example", None)).await;
    let homed = created(&mut ws, open("https://open.example", Some("https://elsewhere.example"))).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(browser_url(&spaces[0], &plain), "https://open.example");
    assert_eq!(browser_url(&spaces[0], &homed), "https://elsewhere.example");

    // A rendering client, standing in for the Mac app or a phone, which must be told the new
    // layout and never asked to go anywhere.
    let mut renderer = connect(&url).await;
    renderer
        .send(Message::Text(serde_json::to_string(&ClientMsg::RenderOffer { kind: wheel_proto::ClientKind::Mac }).unwrap().into()))
        .await
        .unwrap();
    let _ = layout(&mut renderer).await;

    // 3. `pane_home` with a url sets it; without one it returns it.
    assert_eq!(held(call(&mut ws, home(Some("https://three.example/h"))).await), "https://three.example/h");
    assert_eq!(held(call(&mut ws, home(None)).await), "https://three.example/h");
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(browser_url(&spaces[0], &pane), "https://three.example/h");

    // 6. A page a pane may not open is refused and the old home stays.
    for bad in ["javascript:alert(1)", "data:text/html,<p>x", "file://otherhost/x", "https://", ""] {
        assert!(
            matches!(call(&mut ws, home(Some(bad))).await, ServerMsg::Error { .. }),
            "setting the home to {bad:?}"
        );
    }
    assert_eq!(held(call(&mut ws, home(None)).await), "https://three.example/h", "a refusal leaves the home");

    // The change reached the rendering client as a layout, and no browser was asked to move.
    renderer
        .send(Message::Text(serde_json::to_string(&ClientMsg::Status { req: Some(98) }).unwrap().into()))
        .await
        .unwrap();
    let mut saw_home = false;
    loop {
        match recv(&mut renderer).await {
            ServerMsg::InspectPane { .. } => panic!("a home change asked a browser to move"),
            ServerMsg::Spaces { spaces, .. } => {
                saw_home |= browser_url(&spaces[0], &pane) == "https://three.example/h";
            }
            ServerMsg::Status { spaces, .. } => {
                saw_home |= browser_url(&spaces[0], &pane) == "https://three.example/h";
                break;
            }
            _ => {}
        }
    }
    assert!(saw_home, "the rendering client got the layout holding the new home");
    while let Ok(frame) = tokio::time::timeout(Duration::from_millis(100), renderer.next()).await {
        if let Some(Ok(Message::Text(text))) = frame {
            assert!(!text.contains("inspect_pane"), "a home change asked a browser to move: {text}");
        }
    }

    // 4. Any connection may set it (wheeld logs the pane, the client and the page); a second
    // connection sets it too, and the first sees it.
    let mut other = connect(&url).await;
    assert_eq!(held(call(&mut other, home(Some("https://four.example"))).await), "https://four.example");
    assert_eq!(held(call(&mut ws, home(None)).await), "https://four.example");

    // 5. A restart with the same state file keeps the home.
    serving.abort();
    let (url, _) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    assert_eq!(held(call(&mut ws, home(None)).await), "https://four.example");
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(browser_url(&spaces[0], &pane), "https://four.example");
    common::remove(&base);
}

/// A browser pane's console: entries reported by the page are kept, read back oldest first, told
/// to every client, and dropped by the next page load; a pane that is not a browser, or does not
/// exist, is refused with its own message.
#[tokio::test(flavor = "multi_thread")]
async fn a_browser_panes_console_is_kept_read_followed_and_cleared_on_load() {
    let base = std::env::temp_dir().join(format!("wheel-console-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let (url, _serving) = start_daemon(Some(base.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    // The reporting connection is the Mac app, as its render offer says.
    ws.send(Message::Text(serde_json::to_string(&ClientMsg::RenderOffer { kind: wheel_proto::ClientKind::Mac }).unwrap().into()))
        .await
        .unwrap();
    let mut other = connect(&url).await;
    created(&mut ws, new_space(&project.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    let entry = |time, level: &str, text: &str| wheel_proto::ConsoleEntry {
        time,
        level: level.into(),
        text: text.into(),
        url: Some("http://x/app.js".into()),
        line: Some(3),
    };
    let report = |reset, entries| ClientMsg::PaneConsole {
        req: Some(40),
        pane: pane.clone(),
        reset,
        entries,
    };
    let read = |since| ClientMsg::PaneConsoleRead {
        req: Some(41),
        pane: pane.clone(),
        since,
        on: None,
    };

    // An empty pane is not a browser pane.
    assert!(
        matches!(call(&mut ws, read(None)).await, ServerMsg::Error { message, .. } if message.contains("is not a browser pane")),
    );
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(30),
            pane: pane.clone(),
            kind: NewPaneKind::Browser,
            artifact: None,
            scope: None,
            url: Some("https://example.com/0".into()),
            plugin: None,
        },
    )
    .await;
    settled(&mut other).await;

    ok(&mut ws, report(true, vec![entry(100, "log", "loaded")])).await;
    ok(&mut ws, report(false, vec![entry(200, "error", "boom")])).await;
    let ServerMsg::Console { entries, .. } = call(&mut ws, read(None)).await else {
        panic!("a read replies console");
    };
    assert_eq!(
        entries.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(),
        ["loaded", "boom"]
    );
    let ServerMsg::Console { entries, .. } = call(&mut ws, read(Some(100))).await else {
        panic!("a read replies console");
    };
    assert_eq!(entries, vec![entry(200, "error", "boom")]);

    // The other client was told both batches.
    let mut told = Vec::new();
    while told.len() < 2 {
        if let ServerMsg::PaneConsoleAppended {
            pane: which,
            on,
            entries,
        } = recv(&mut other).await
        {
            assert_eq!(which, pane);
            assert_eq!(on, "mac", "the Mac app's connection reports the Mac's page");
            told.extend(entries);
        }
    }
    assert_eq!(told.len(), 2);

    // A page load drops what came before it.
    ok(&mut ws, report(true, vec![entry(300, "log", "again")])).await;
    let ServerMsg::Console { entries, .. } = call(&mut ws, read(None)).await else {
        panic!("a read replies console");
    };
    assert_eq!(entries, vec![entry(300, "log", "again")]);

    let ServerMsg::Error { message, .. } = call(
        &mut ws,
        ClientMsg::PaneConsoleRead {
            req: Some(42),
            pane: "p999".into(),
            since: None,
            on: None,
        },
    )
    .await
    else {
        panic!("a missing pane is refused");
    };
    assert!(message.contains("no such pane"), "{message}");
    common::remove(&base);
}

/// `status` counts every client message the daemon handled by client and op, which is how a check
/// tells a client that asks once from one that asks on every redraw.
#[tokio::test(flavor = "multi_thread")]
async fn status_counts_the_messages_it_handled_by_client_and_op() {
    let base = std::env::temp_dir().join(format!("wheel-requests-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let (url, _serving) = start_daemon(Some(base.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&project.to_string_lossy())).await;
    for _ in 0..3 {
        saves(&mut ws).await;
    }
    let requests = match call(&mut ws, ClientMsg::Status { req: Some(98) }).await {
        ServerMsg::Status { requests, .. } => requests,
        other => panic!("expected status, got {other:?}"),
    };
    assert_eq!(requests.get("local space_create"), Some(&1), "{requests:?}");
    // Three `saves` calls; the status answering now is counted once it has been handled.
    assert_eq!(requests.get("local status"), Some(&3), "{requests:?}");
}

/// How many times the daemon has written its layout.
async fn saves(ws: &mut Ws) -> u64 {
    match call(ws, ClientMsg::Status { req: Some(99) }).await {
        ServerMsg::Status { layout_saves, .. } => layout_saves,
        other => panic!("expected status, got {other:?}"),
    }
}

/// Read frames until nothing has arrived for a moment, so a later `recv` sees only what follows.
async fn settled(ws: &mut Ws) {
    while tokio::time::timeout(Duration::from_millis(100), ws.next())
        .await
        .is_ok()
    {}
}

/// What `pane` shows in `space`.
fn kind_of(space: &SpaceInfo, pane: &str) -> Option<PaneKind> {
    fn find(node: &Node, pane: &str) -> Option<PaneKind> {
        match node {
            Node::Pane { id, kind, .. } if id == pane => Some(kind.clone()),
            Node::Pane { .. } => None,
            Node::Split { a, b, .. } => find(a, pane).or_else(|| find(b, pane)),
        }
    }
    find(&space.root, pane)
}

/// The page `pane` is on, for a pane that is a browser pane. Panics for anything else, because a
/// test asking a pane which page it is on has already asserted that it is a browser.
fn browser_url(space: &SpaceInfo, pane: &str) -> String {
    match kind_of(space, pane) {
        Some(PaneKind::Browser { url, .. }) => url,
        other => panic!("{pane} is not a browser pane: {other:?}"),
    }
}

/// Every setting resolves a project's `wheel.toml` over the machine's over wheel's own default,
/// and says which of the three a value came from. A write keeps the rest of the file, reaches
/// every connection, and is refused — without touching the file — for a key wheel does not have
/// or a value the key does not take.
#[tokio::test(flavor = "multi_thread")]
async fn settings_resolve_project_over_machine_over_default() {
    let base = std::env::temp_dir().join(format!("wheel-settings-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let (url, _) = start_daemon(Some(base.join("spaces.json"))).await;
    let machine_file = instance_dir(Some(&base.join("spaces.json"))).join("wheel.toml");
    let project_file = project.join("wheel.toml");
    let mut ws = connect(&url).await;
    // A second connection: a write reaches every client, not only the one that asked.
    let mut other = connect(&url).await;
    created(&mut ws, new_space(&project.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let space = spaces[0].id.clone();
    let home = "browser.homepage";

    // With neither file written, every value is wheel's own.
    let all = settings_of(&mut ws, None).await;
    let one = all.iter().find(|s| s.key == home).expect("the key exists");
    assert_eq!(
        (one.value.as_str(), one.origin, one.default.as_str()),
        ("about:blank", SettingOrigin::Default, "about:blank")
    );
    assert!(!one.help.is_empty(), "a key carries its own help: {one:?}");

    // A machine-wide write is what a space with no file of its own falls back to.
    let all = set_setting(&mut ws, home, "https://machine.example", None, true)
        .await
        .unwrap();
    let one = all.iter().find(|s| s.key == home).unwrap();
    assert_eq!(
        (one.value.as_str(), one.origin),
        ("https://machine.example", SettingOrigin::Machine)
    );
    assert!(machine_file.is_file(), "it wrote the instance directory");
    assert!(
        !project_file.exists(),
        "and not the project: {}",
        project_file.display()
    );
    // The other connection was told, and the list is labelled with the space it was resolved for
    // — none, since the write named none and the daemon has no active space — rather than with
    // the layer that was written.
    let (space_told, told) = settings_broadcast(&mut other).await;
    assert_eq!(space_told, None);
    assert_eq!(
        told.iter().find(|s| s.key == home).unwrap().value,
        "https://machine.example"
    );

    // A project write wins for that space, and leaves the machine value in force for another.
    std::fs::write(&project_file, "# a person's own file\nother = 1\n").unwrap();
    let all = set_setting(
        &mut ws,
        home,
        "https://project.example",
        Some(&space),
        false,
    )
    .await
    .unwrap();
    let one = all.iter().find(|s| s.key == home).unwrap();
    assert_eq!(
        (one.value.as_str(), one.origin),
        ("https://project.example", SettingOrigin::Project)
    );
    // Each layer's own value travels with the one in force, so a reader sees what the project's
    // value hides.
    assert_eq!(
        (one.project.as_deref(), one.machine.as_deref()),
        (
            Some("https://project.example"),
            Some("https://machine.example")
        )
    );
    let written = std::fs::read_to_string(&project_file).unwrap();
    assert!(
        written.contains("other = 1"),
        "the rest of the file survives: {written:?}"
    );
    assert!(written.contains("https://project.example"), "{written:?}");
    let (space_told, _) = settings_broadcast(&mut other).await;
    assert_eq!(space_told.as_deref(), Some(space.as_str()));
    // A second space, which has no file of its own, still falls back to the machine value.
    let second = base.join("other");
    std::fs::create_dir_all(&second).unwrap();
    created(&mut ws, new_space(&second.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let elsewhere = spaces
        .iter()
        .find(|s| s.first_cwd().is_some_and(|c| c.ends_with("other")))
        .expect("the second space")
        .id
        .clone();
    let all = settings_of(&mut ws, Some(&elsewhere)).await;
    let one = all.iter().find(|s| s.key == home).unwrap();
    assert_eq!(
        (one.value.as_str(), one.origin),
        ("https://machine.example", SettingOrigin::Machine)
    );

    // A key wheel does not have, and a value the key does not take, are both refused — and the
    // file they would have been written to is left exactly as it was.
    let before = std::fs::read_to_string(&project_file).unwrap();
    for (key, value) in [
        ("browser.homepge", "https://typo.example"),
        (home, "example.com"),
        (home, "file://otherhost/etc/passwd"),
        (home, "javascript:alert(1)"),
        (home, ""),
    ] {
        let e = set_setting(&mut ws, key, value, Some(&space), false)
            .await
            .expect_err(&format!("{key}={value:?} is refused"));
        assert!(!e.is_empty(), "{key}={value:?}");
        assert_eq!(
            std::fs::read_to_string(&project_file).unwrap(),
            before,
            "{key}={value:?} wrote the file"
        );
    }

    // The daemon has no space being shown: a project write that names no space is refused,
    // naming `--space`, and writes nothing.
    let refused = set_setting(&mut ws, home, "https://noname.example", None, false)
        .await
        .expect_err("a project write with no space is refused");
    assert!(refused.contains("--space"), "{refused}");
    assert!(!base.join("other/wheel.toml").exists(), "nothing was written");

    // A machine-wide write is told the truth about where it landed: the list comes back for no
    // space at all, so it shows the machine value that won there.
    let all = set_setting(&mut ws, home, "https://second-machine.example", None, true)
        .await
        .unwrap();
    let one = all.iter().find(|s| s.key == home).unwrap();
    assert_eq!(
        (one.value.as_str(), one.origin),
        ("https://second-machine.example", SettingOrigin::Machine),
        "{one:?}"
    );
    let (space_told, _) = settings_broadcast(&mut other).await;
    assert_eq!(space_told, None);
    // And the space that has no project value does see the new machine value.
    let all = settings_of(&mut ws, Some(&space)).await;
    let one = all.iter().find(|s| s.key == home).unwrap();
    assert_eq!(one.value, "https://project.example", "s1 sets its own");

    // A space id nothing has is refused, rather than quietly answered with the machine view.
    let msg = ClientMsg::SettingsLs {
        req: Some(62),
        space: Some("s999".into()),
    };
    assert!(
        matches!(call(&mut ws, msg).await, ServerMsg::Error { message, .. } if message.contains("no space s999")),
        "a mistyped space is refused"
    );

    // A value a person wrote by hand that the key does not take is ignored, and the reader is told
    // why rather than being handed it: the next slice opens this page.
    std::fs::write(
        &project_file,
        "[browser]\nhomepage = \"javascript:alert(1)\"\n",
    )
    .unwrap();
    let all = settings_of(&mut ws, Some(&space)).await;
    let one = all.iter().find(|s| s.key == home).unwrap();
    assert_eq!(
        (one.value.as_str(), one.origin),
        ("https://second-machine.example", SettingOrigin::Machine),
        "a refused value falls back: {one:?}"
    );
    let problem = one.problem.as_deref().unwrap_or_default();
    assert!(
        problem.contains("javascript:alert(1)") && problem.contains("wheel.toml"),
        "the reader is told which file and what is wrong: {problem:?}"
    );
    // The same for a value of the wrong type.
    std::fs::write(&project_file, "[browser]\nhomepage = 5\n").unwrap();
    let all = settings_of(&mut ws, Some(&space)).await;
    let one = all.iter().find(|s| s.key == home).unwrap();
    assert_eq!(one.origin, SettingOrigin::Machine);
    assert!(
        one.problem
            .as_deref()
            .unwrap_or_default()
            .contains("integer"),
        "{one:?}"
    );

    // A key whose parent in the file is not a table is refused rather than replacing what is there.
    std::fs::write(&project_file, "browser = 1\n").unwrap();
    let e = set_setting(&mut ws, home, "https://parent.example", Some(&space), false)
        .await
        .expect_err("browser is not a table");
    assert!(e.contains("not a table"), "{e}");
    assert_eq!(
        std::fs::read_to_string(&project_file).unwrap(),
        "browser = 1\n"
    );

    // A damaged project file refuses the write rather than replacing the keys it could not read,
    // and a reader falls back to the machine value instead of failing.
    std::fs::write(&project_file, "{ not toml").unwrap();
    let e = set_setting(&mut ws, home, "https://after.example", Some(&space), false)
        .await
        .expect_err("a file this cannot parse refuses the write");
    assert!(e.contains("not valid TOML"), "{e}");
    assert_eq!(
        std::fs::read_to_string(&project_file).unwrap(),
        "{ not toml",
        "a file this cannot read is left alone"
    );
    let all = settings_of(&mut ws, Some(&space)).await;
    let one = all.iter().find(|s| s.key == home).unwrap();
    assert_eq!(
        (one.value.as_str(), one.origin),
        ("https://second-machine.example", SettingOrigin::Machine)
    );

    // A removal from a file this cannot parse is refused the same way, and leaves it alone.
    let e = unset_setting(&mut ws, home, Some(&space), false)
        .await
        .expect_err("a file this cannot parse refuses the removal");
    assert!(e.contains("not valid TOML"), "{e}");
    assert_eq!(
        std::fs::read_to_string(&project_file).unwrap(),
        "{ not toml"
    );

    // Removing the project's value brings the machine's back, keeps the rest of the file, drops
    // the table it emptied, and reaches every connection.
    std::fs::write(
        &project_file,
        "other = 1\n[browser]\nhomepage = \"https://p.example\"\n",
    )
    .unwrap();
    let all = unset_setting(&mut ws, home, Some(&space), false)
        .await
        .unwrap();
    let one = all.iter().find(|s| s.key == home).unwrap();
    assert_eq!(
        (one.value.as_str(), one.origin, one.project.as_deref()),
        (
            "https://second-machine.example",
            SettingOrigin::Machine,
            None
        )
    );
    let left = std::fs::read_to_string(&project_file).unwrap();
    assert!(
        left.contains("other = 1") && !left.contains("browser"),
        "{left:?}"
    );
    loop {
        let (space_told, told) = settings_broadcast(&mut other).await;
        if told
            .iter()
            .find(|s| s.key == home)
            .unwrap()
            .project
            .is_none()
        {
            assert_eq!(space_told.as_deref(), Some(space.as_str()));
            break;
        }
    }
    // Removing it again changes nothing and is no error.
    unset_setting(&mut ws, home, Some(&space), false)
        .await
        .expect("removing a key the file does not set is not an error");
    assert_eq!(std::fs::read_to_string(&project_file).unwrap(), left);
    // Removing the machine's value leaves wheel's default.
    let all = unset_setting(&mut ws, home, Some(&space), true)
        .await
        .unwrap();
    let one = all.iter().find(|s| s.key == home).unwrap();
    assert_eq!(
        (one.value.as_str(), one.origin, one.machine.as_deref()),
        ("about:blank", SettingOrigin::Default, None)
    );
    // A machine change naming a space nothing has is refused before this machine's file changes.
    let machine_before = std::fs::read_to_string(&machine_file).unwrap_or_default();
    for e in [
        set_setting(&mut ws, home, "https://ghost.example", Some("s999"), true).await,
        unset_setting(&mut ws, home, Some("s999"), true).await,
    ] {
        assert!(e
            .expect_err("an unknown space is refused")
            .contains("no space s999"));
    }
    assert_eq!(
        std::fs::read_to_string(&machine_file).unwrap_or_default(),
        machine_before
    );
    // An unknown key is refused naming the keys there are.
    let e = unset_setting(&mut ws, "browser.homepge", Some(&space), false)
        .await
        .expect_err("an unknown key is refused");
    assert!(e.contains("browser.homepage"), "{e}");

    // Nothing about settings is in the saved layout.
    let saved = std::fs::read_to_string(base.join("spaces.json")).unwrap();
    assert!(!saved.contains("homepage"), "{saved}");
    common::remove(&base);
}

/// Every setting as the daemon resolves it for `space`.
async fn settings_of(ws: &mut Ws, space: Option<&str>) -> Vec<wheel_proto::SettingInfo> {
    let msg = ClientMsg::SettingsLs {
        req: Some(60),
        space: space.map(str::to_string),
    };
    match call(ws, msg).await {
        ServerMsg::Settings { settings, .. } => settings,
        other => panic!("expected settings, got {other:?}"),
    }
}

/// The chat keys carry their kind and bounds, take a number from the project over the machine,
/// are written to the file as numbers, and a refused value is a problem on the key with the layer
/// below in force.
#[tokio::test(flavor = "multi_thread")]
async fn chat_font_size_resolves_per_layer_and_refuses_out_of_range() {
    let base = std::env::temp_dir().join(format!("wheel-chat-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let (url, _) = start_daemon(Some(base.join("spaces.json"))).await;
    let machine_file = instance_dir(Some(&base.join("spaces.json"))).join("wheel.toml");
    let project_file = project.join("wheel.toml");
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&project.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let space = spaces[0].id.clone();
    let key = "chat.font.size";

    let all = settings_of(&mut ws, Some(&space)).await;
    let ids: Vec<&str> = all.iter().map(|s| s.key.as_str()).collect();
    for expected in [
        "chat.font.family",
        "chat.line_height",
        "chat.paragraph_spacing",
        "chat.limit_width",
        "chat.density",
        "chat.footer.items",
        "code.theme",
        "code.line_numbers",
    ] {
        assert!(ids.contains(&expected), "{expected} missing from {ids:?}");
    }
    let one = all.iter().find(|s| s.key == key).unwrap();
    assert_eq!(
        (one.value.as_str(), one.default.as_str(), one.min, one.max),
        ("14", "14", Some(10.0), Some(22.0))
    );
    assert_eq!(one.kind, wheel_proto::SettingKind::Int);
    assert!(!one.machine_only);

    set_setting(&mut ws, key, "15", None, true).await.unwrap();
    let all = set_setting(&mut ws, key, "17", Some(&space), false)
        .await
        .unwrap();
    let one = all.iter().find(|s| s.key == key).unwrap();
    assert_eq!(
        (one.value.as_str(), one.origin, one.machine.as_deref()),
        ("17", SettingOrigin::Project, Some("15"))
    );
    assert!(
        std::fs::read_to_string(&project_file)
            .unwrap()
            .contains("size = 17"),
        "a number is written as a number"
    );

    let e = set_setting(&mut ws, key, "40", Some(&space), false)
        .await
        .unwrap_err();
    assert!(e.contains("10 to 22"), "{e}");
    let e = set_setting(&mut ws, "chat.density", "tight", None, true)
        .await
        .unwrap_err();
    assert!(e.contains("compact, comfortable, spacious"), "{e}");

    // A hand-written 40 is a problem on the key, and the machine's 15 stays in force.
    std::fs::write(&project_file, "[chat.font]\nsize = 40\n").unwrap();
    let all = settings_of(&mut ws, Some(&space)).await;
    let one = all.iter().find(|s| s.key == key).unwrap();
    assert_eq!(
        (one.value.as_str(), one.origin),
        ("15", SettingOrigin::Machine)
    );
    assert!(one
        .problem
        .as_deref()
        .unwrap_or_default()
        .contains("10 to 22"));

    // A weight written as a bare number is the choice 600.
    std::fs::write(&project_file, "[chat.bold]\nweight = 600\n").unwrap();
    let all = settings_of(&mut ws, Some(&space)).await;
    let weight = all.iter().find(|s| s.key == "chat.bold.weight").unwrap();
    assert_eq!(
        (weight.value.as_str(), weight.origin, weight.problem.as_deref()),
        ("600", SettingOrigin::Project, None)
    );

    let all = unset_setting(&mut ws, key, None, true).await.unwrap();
    assert_eq!(all.iter().find(|s| s.key == key).unwrap().machine, None);
    assert!(!std::fs::read_to_string(&machine_file)
        .unwrap_or_default()
        .contains("size"));
    common::remove(&base);
}

/// The terminal keys carry their kinds and bounds, the project's value wins over the machine's, and
/// a font name or a theme the terminal cannot use is refused.
#[tokio::test(flavor = "multi_thread")]
async fn terminal_appearance_keys_resolve_per_layer_and_refuse_bad_values() {
    let base = std::env::temp_dir().join(format!("wheel-term-look-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let (url, _) = start_daemon(Some(base.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&project.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let space = spaces[0].id.clone();

    let all = settings_of(&mut ws, Some(&space)).await;
    let get = |all: &[wheel_proto::SettingInfo], k: &str| {
        all.iter()
            .find(|s| s.key == k)
            .unwrap_or_else(|| panic!("{k} missing"))
            .clone()
    };
    let size = get(&all, "terminal.font.size");
    assert_eq!(
        (size.value.as_str(), size.min, size.max, size.kind),
        ("14", Some(8.0), Some(36.0), wheel_proto::SettingKind::Int)
    );
    let theme = get(&all, "terminal.theme");
    assert_eq!(theme.choices, ["default", "solarized", "gruvbox", "github"]);
    assert_eq!(get(&all, "terminal.cursor.style").value, "block");
    assert_eq!(get(&all, "terminal.cursor.blink").value, "true");
    assert_eq!(
        get(&all, "terminal.line_height").kind,
        wheel_proto::SettingKind::Float
    );

    set_setting(&mut ws, "terminal.font.size", "15", None, true)
        .await
        .unwrap();
    let all = set_setting(&mut ws, "terminal.font.size", "18", Some(&space), false)
        .await
        .unwrap();
    let size = get(&all, "terminal.font.size");
    assert_eq!(
        (size.value.as_str(), size.origin, size.machine.as_deref()),
        ("18", SettingOrigin::Project, Some("15"))
    );
    let all = set_setting(
        &mut ws,
        "terminal.font.family",
        "JetBrains Mono",
        None,
        true,
    )
    .await
    .unwrap();
    assert_eq!(get(&all, "terminal.font.family").value, "JetBrains Mono");

    let e = set_setting(&mut ws, "terminal.font.size", "4", None, true)
        .await
        .unwrap_err();
    assert!(e.contains("8 to 36"), "{e}");
    let e = set_setting(&mut ws, "terminal.font.family", "a\nb", None, true)
        .await
        .unwrap_err();
    assert!(e.contains("font family"), "{e}");
    let e = set_setting(&mut ws, "terminal.theme", "neon", None, true)
        .await
        .unwrap_err();
    assert!(e.contains("default, solarized, gruvbox, github"), "{e}");
    common::remove(&base);
}

/// `terminal.shell` takes only an absolute path to an executable file: a write of anything else is
/// refused with the reason, and a hand-written value that fails the same check is reported on the
/// key while the default stays in force.
#[tokio::test]
async fn terminal_shell_is_accepted_only_as_an_executable_path() {
    let base = std::env::temp_dir().join(format!("wheel-shell-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let (url, _) = start_daemon(Some(base.join("spaces.json"))).await;
    let machine_file = instance_dir(Some(&base.join("spaces.json"))).join("wheel.toml");
    let mut ws = connect(&url).await;
    let key = "terminal.shell";

    let all = settings_of(&mut ws, None).await;
    let one = all.iter().find(|s| s.key == key).expect("the key exists");
    assert_eq!(
        (one.value.as_str(), one.origin),
        ("", SettingOrigin::Default)
    );

    for (bad, why) in [
        ("zsh", "absolute"),
        ("/nonexistent/shell", "cannot be read"),
        ("/etc", "not a file"),
        ("/etc/hosts", "not executable"),
    ] {
        let e = set_setting(&mut ws, key, bad, None, true)
            .await
            .unwrap_err();
        assert!(e.contains(why), "{bad:?}: {e}");
    }
    assert!(!machine_file.exists(), "a refused value writes nothing");

    let all = set_setting(&mut ws, key, "/bin/sh", None, true)
        .await
        .unwrap();
    let one = all.iter().find(|s| s.key == key).unwrap();
    assert_eq!(
        (one.value.as_str(), one.origin),
        ("/bin/sh", SettingOrigin::Machine)
    );

    std::fs::write(&machine_file, "[terminal]\nshell = \"/etc/hosts\"\n").unwrap();
    let all = settings_of(&mut ws, None).await;
    let one = all.iter().find(|s| s.key == key).unwrap();
    assert_eq!(
        (one.value.as_str(), one.origin),
        ("", SettingOrigin::Default),
        "a hand-written value that fails the check is ignored: {one:?}"
    );
    let problem = one.problem.as_deref().unwrap_or_default();
    assert!(problem.contains("not executable"), "{problem:?}");
    common::remove(&base);
}

/// Write one setting; the settings it resolves to afterwards, or the daemon's refusal.
async fn set_setting(
    ws: &mut Ws,
    key: &str,
    value: &str,
    space: Option<&str>,
    machine: bool,
) -> Result<Vec<wheel_proto::SettingInfo>, String> {
    let msg = ClientMsg::SettingSet {
        req: Some(61),
        key: key.to_string(),
        value: value.to_string(),
        space: space.map(str::to_string),
        machine,
    };
    match call(ws, msg).await {
        ServerMsg::Settings { settings, .. } => Ok(settings),
        ServerMsg::Error { message, .. } => Err(message),
        other => panic!("expected settings or an error, got {other:?}"),
    }
}

/// Remove one setting; the settings it resolves to afterwards, or the daemon's refusal.
async fn unset_setting(
    ws: &mut Ws,
    key: &str,
    space: Option<&str>,
    machine: bool,
) -> Result<Vec<wheel_proto::SettingInfo>, String> {
    let msg = ClientMsg::SettingUnset {
        req: Some(63),
        key: key.to_string(),
        space: space.map(str::to_string),
        machine,
    };
    match call(ws, msg).await {
        ServerMsg::Settings { settings, .. } => Ok(settings),
        ServerMsg::Error { message, .. } => Err(message),
        other => panic!("expected settings or an error, got {other:?}"),
    }
}

/// The next settings broadcast: the space it was resolved for, and the settings.
async fn settings_broadcast(ws: &mut Ws) -> (Option<String>, Vec<wheel_proto::SettingInfo>) {
    loop {
        if let ServerMsg::Settings {
            req: None,
            space,
            settings,
        } = recv(ws).await
        {
            return (space, settings);
        }
    }
}

/// A command that fails the same way on every run is retried at `every` only three times: the timer
/// then reports `backing_off` with the longer wait, and a run that works puts it back to `ticking`.
#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_failing_alike_backs_the_timer_off() {
    let base = std::env::temp_dir().join(format!("wheel-backoff-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let page = base.join(".wheel/artifacts/flaky");
    std::fs::create_dir_all(&page).unwrap();
    std::fs::write(page.join("index.html"), "<p>flaky</p>").unwrap();
    let command = "if [ -e \"$WHEEL_SPACE_DIR/fixed\" ]; then exit 0; fi; echo gone >&2; exit 1";
    register(
        &base,
        "flaky",
        &page,
        &format!(
            "title = \"Flaky\"\nevery = 1\ncommand = {}\n",
            toml::Value::from(command)
        ),
    );
    let (url, _) = start_daemon(Some(base.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&base.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(10),
            pane: pane.clone(),
            kind: NewPaneKind::Web,
            artifact: Some("flaky".into()),
            scope: None,
            url: None,
            plugin: None,
        },
    )
    .await;

    // The opening run and two ticks fail alike; the third failure starts the backoff at 2s.
    ran(&mut ws, &pane, 3).await;
    let row = refreshes(&mut ws)
        .await
        .into_iter()
        .find(|r| r.pane == pane)
        .unwrap();
    assert_eq!(
        (row.timer, row.backoff_secs),
        (TimerState::BackingOff, Some(2)),
        "{row:?}"
    );

    // Fixed: the next run works and the timer is back at its interval.
    std::fs::write(base.join("fixed"), "").unwrap();
    ask_refresh(&mut ws, &pane).await;
    refresh_reply(&mut ws).await.unwrap();
    let row = refreshes(&mut ws)
        .await
        .into_iter()
        .find(|r| r.pane == pane)
        .unwrap();
    assert_eq!(
        (row.timer, row.backoff_secs),
        (TimerState::Ticking, None),
        "{row:?}"
    );
}

/// `every` runs the refresh on a timer for the pane showing the artifact, through the same runner
/// the open and on-demand paths use: the run count climbs with nobody asking, a run that outlasts
/// its own interval is not overlapped by the next tick, and an entry that drops or regains `every`
/// stops and resumes the runs without reopening the pane.
#[tokio::test(flavor = "multi_thread")]
async fn every_runs_the_refresh_on_a_timer() {
    let base = std::env::temp_dir().join(format!("wheel-timer-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let clock = base.join(".wheel/artifacts/clock");
    std::fs::create_dir_all(&clock).unwrap();
    std::fs::write(clock.join("index.html"), "<p>clock</p>").unwrap();
    // Each run marks its own start and end in one file, and takes longer than the interval asks
    // for, so two runs overlapping would interleave those marks.
    let command =
        "printf '(' >> \"$WHEEL_DATA_DIR/log\"; sleep 1.2; printf ')' >> \"$WHEEL_DATA_DIR/log\"";
    register(
        &base,
        "clock",
        &clock,
        &format!(
            "title = \"Clock\"\nevery = 1\ncommand = {}\n",
            toml::Value::from(command)
        ),
    );
    let (url, _) = start_daemon(Some(base.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&base.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    let data = instance_dir(Some(&base.join("spaces.json")))
        .join("panes")
        .join(&pane);
    let web = ClientMsg::PaneSetKind {
        files: None,
        home: None,
        req: Some(10),
        pane: pane.clone(),
        kind: NewPaneKind::Web,
        artifact: Some("clock".into()),
        scope: None,
        url: None,
        plugin: None,
    };
    ok(&mut ws, web.clone()).await;

    // Three runs with nobody asking for one: the opening run, then a tick every second.
    let first = ran(&mut ws, &pane, 1).await;
    ran(&mut ws, &pane, 3).await;
    let row = refreshes(&mut ws)
        .await
        .into_iter()
        .find(|r| r.pane == pane)
        .expect("a row for the refreshing pane");
    assert_eq!((row.every, row.timer), (Some(1), TimerState::Ticking));
    assert!(row.runs >= 3, "{row:?}");
    let last = row.last.clone().unwrap();
    assert!(
        last.started_ms > first.started_ms,
        "the last run's time advances: {} then {}",
        first.started_ms,
        last.started_ms
    );
    assert!(
        std::fs::read_to_string(data.join("log"))
            .unwrap()
            .replace("()", "")
            .is_empty(),
        "every run finished before the next began: {:?}",
        std::fs::read_to_string(data.join("log"))
    );
    assert!(
        matches!(
            call(&mut ws, ClientMsg::Status { req: Some(80) }).await,
            ServerMsg::Status { perms, .. } if perms.is_empty()
        ),
        "no tick raised a request"
    );

    // An entry that stops asking for a timer stops the runs without ending the timer, and asking
    // for one again resumes it — neither needs the pane reopened.
    let every = |secs: Option<u64>| {
        let mut text = format!(
            "title = \"Clock\"\ncommand = {}\n",
            toml::Value::from(command)
        );
        if let Some(secs) = secs {
            text.push_str(&format!("every = {secs}\n"));
        }
        register(&base, "clock", &clock, &text);
    };
    every(None);
    let idled = loop {
        let row = refreshes(&mut ws)
            .await
            .into_iter()
            .find(|r| r.pane == pane)
            .unwrap();
        if row.timer == TimerState::Idle {
            break row.runs;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let row = refreshes(&mut ws)
        .await
        .into_iter()
        .find(|r| r.pane == pane)
        .unwrap();
    assert_eq!(
        (row.runs, row.every, row.timer),
        (idled, None, TimerState::Idle),
        "an entry asking for no timer runs nothing"
    );
    every(Some(1));
    ran(&mut ws, &pane, idled + 1).await;

    // A pane opened on an entry asking for no timer has none, and says so even once the entry
    // asks for one: that takes effect when the pane next shows the artifact, as a new `command`
    // does. The record never claims a timer this pane has not got.
    every(None);
    ok(&mut ws, web.clone()).await;
    ran(&mut ws, &pane, 1).await;
    every(Some(1));
    ask_refresh(&mut ws, &pane).await;
    let row = refresh_reply(&mut ws).await.unwrap();
    assert_eq!(
        (row.every, row.timer),
        (Some(1), TimerState::Off),
        "{row:?}"
    );
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let after = refreshes(&mut ws)
        .await
        .into_iter()
        .find(|r| r.pane == pane)
        .unwrap();
    assert_eq!(
        (after.runs, after.timer),
        (row.runs, TimerState::Off),
        "nothing ticks for a pane that opened without an interval"
    );

    // The pane stopping showing the artifact stops the timer with everything else it owns.
    ok(&mut ws, web).await;
    ran(&mut ws, &pane, 2).await;
    ok(&mut ws, terminal(&pane)).await;
    assert!(refreshes(&mut ws).await.is_empty());
    let stopped = std::fs::read_to_string(data.join("log")).unwrap_or_default();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(
        std::fs::read_to_string(data.join("log")).unwrap_or_default(),
        stopped,
        "no tick ran after the pane changed kind"
    );
    common::remove(&base);
}

#[tokio::test(flavor = "multi_thread")]
async fn repointing_an_artifacts_entry_moves_the_open_panes_watch() {
    let base = std::env::temp_dir().join(format!("wheel-repoint-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let old = base.join("old");
    let new = base.join("new");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::create_dir_all(&new).unwrap();
    register(&base, "site", &old, "");
    let state_file = base.join("spaces.json");
    let saved = serde_json::json!({
        "spaces": [{"id": "s1", "name": "one", "focus": "p2",
                    "root": {"node": "pane", "id": "p2", "kind": "web", "scope": "project", "name": "site", "cwd": base}}],
        "next_id": 10,
    });
    std::fs::write(&state_file, saved.to_string()).unwrap();

    let (url, _) = start_daemon(Some(state_file)).await;
    let mut ws = connect(&url).await;
    let mut events = connect(&url).await;
    let at = |path: &std::path::Path| Some(path.to_string_lossy().into_owned());
    watch_until(&mut ws, "p2", WatchRole::Artifact, |w| {
        w.is_some_and(|w| w.watching == at(&old))
    })
    .await;

    register(&base, "site", &new, "");
    watch_until(&mut ws, "p2", WatchRole::Artifact, |w| {
        w.is_some_and(|w| w.dir == new.to_string_lossy() && w.watching == at(&new) && !w.waiting)
    })
    .await;
    reloaded(&mut events, "p2").await;

    // The new folder's edits reload the pane; the old folder's no longer do.
    tokio::time::sleep(Duration::from_millis(300)).await;
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(50), events.next()).await {}
    std::fs::write(old.join("index.html"), "<p>old</p>").unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(800), reloaded(&mut events, "p2"))
            .await
            .is_err(),
        "the old folder still reloads the pane"
    );
    std::fs::write(new.join("index.html"), "<p>new</p>").unwrap();
    reloaded(&mut events, "p2").await;
    common::remove(&base);
}

/// A post's renderer watch follows the entry: it waits while the renderer is missing when the pane
/// opens, moves onto the renderer once one is registered, and moves again when the post is pointed
/// at another renderer.
#[tokio::test(flavor = "multi_thread")]
async fn a_posts_renderer_watch_follows_its_entry() {
    let base = std::env::temp_dir().join(format!("wheel-post-follow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let (data, first, second) = (base.join("data"), base.join("first"), base.join("second"));
    for d in [&data, &first, &second] {
        std::fs::create_dir_all(d).unwrap();
    }
    register(&base, "note", &data, "renderer = \"viewer\"\n");
    let state_file = base.join("spaces.json");
    let saved = serde_json::json!({
        "spaces": [{"id": "s1", "name": "one", "focus": "p2",
                    "root": {"node": "pane", "id": "p2", "kind": "web", "scope": "project", "name": "note", "cwd": base}}],
        "next_id": 10,
    });
    std::fs::write(&state_file, saved.to_string()).unwrap();

    let (url, _) = start_daemon(Some(state_file)).await;
    let mut ws = connect(&url).await;
    let mut events = connect(&url).await;
    let at = |path: &std::path::Path| Some(path.to_string_lossy().into_owned());

    // No renderer yet: the watch waits on the folder holding the wheel.toml.
    watch_until(&mut ws, "p2", WatchRole::Artifact, |w| {
        w.is_some_and(|w| w.waiting && w.watching == at(&base))
    })
    .await;

    register(&base, "viewer", &first, "");
    watch_until(&mut ws, "p2", WatchRole::Artifact, |w| {
        w.is_some_and(|w| w.watching == at(&first) && !w.waiting)
    })
    .await;
    reloaded(&mut events, "p2").await;

    register(&base, "viewer", &second, "");
    watch_until(&mut ws, "p2", WatchRole::Artifact, |w| {
        w.is_some_and(|w| w.watching == at(&second) && !w.waiting)
    })
    .await;

    // The post's own folder moves the data watch too.
    let moved = base.join("moved");
    std::fs::create_dir_all(&moved).unwrap();
    register(&base, "note", &moved, "renderer = \"viewer\"\n");
    watch_until(&mut ws, "p2", WatchRole::Data, |w| {
        w.is_some_and(|w| w.watching == at(&moved) && !w.waiting)
    })
    .await;
    common::remove(&base);
}

/// A project post drawn by a machine renderer follows the machine `wheel.toml`: the watch moves
/// onto the renderer when it is registered there and back to waiting when it is deleted.
#[tokio::test(flavor = "multi_thread")]
async fn a_posts_renderer_watch_follows_the_other_scopes_wheel_toml() {
    let base = std::env::temp_dir().join(format!("wheel-post-scope-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (proj, inst) = (base.join("proj"), base.join("inst"));
    let (data, viewer) = (base.join("data"), base.join("viewer"));
    for d in [&proj, &inst, &data, &viewer] {
        std::fs::create_dir_all(d).unwrap();
    }
    let base = base.canonicalize().unwrap();
    let (proj, inst) = (base.join("proj"), base.join("inst"));
    let (data, viewer) = (base.join("data"), base.join("viewer"));
    register(&proj, "note", &data, "renderer = \"viewer\"\n");
    let state_file = inst.join("spaces.json");
    let saved = serde_json::json!({
        "spaces": [{"id": "s1", "name": "one", "focus": "p2",
                    "root": {"node": "pane", "id": "p2", "kind": "web", "scope": "project", "name": "note", "cwd": proj}}],
        "next_id": 10,
    });
    std::fs::write(&state_file, saved.to_string()).unwrap();

    let (url, _) = start_daemon(Some(state_file)).await;
    let mut ws = connect(&url).await;
    let at = |path: &std::path::Path| Some(path.to_string_lossy().into_owned());

    watch_until(&mut ws, "p2", WatchRole::Artifact, |w| {
        w.is_some_and(|w| w.waiting && w.watching == at(&proj))
    })
    .await;

    // The renderer is registered in the machine's wheel.toml, not the post's.
    register(&inst, "viewer", &viewer, "");
    watch_until(&mut ws, "p2", WatchRole::Artifact, |w| {
        w.is_some_and(|w| w.watching == at(&viewer) && !w.waiting)
    })
    .await;

    std::fs::write(inst.join("wheel.toml"), "").unwrap();
    watch_until(&mut ws, "p2", WatchRole::Artifact, |w| {
        w.is_some_and(|w| w.waiting && w.watching == at(&proj))
    })
    .await;
    common::remove(&base);
}

/// A tree as text: a pane is its id, a horizontal split `(a|b)`, a vertical one `(a/b)`.
fn shape(node: &Node) -> String {
    match node {
        Node::Pane { id, .. } => id.clone(),
        Node::Split { axis, a, b, .. } => {
            let bar = if *axis == Axis::Horizontal { '|' } else { '/' };
            format!("({}{bar}{})", shape(a), shape(b))
        }
    }
}

async fn root_shape(ws: &mut Ws) -> String {
    let (spaces, _) = layout(ws).await;
    shape(&spaces[0].root)
}

fn swap_msg(pane: &str, with: &str) -> ClientMsg {
    ClientMsg::PaneSwap {
        req: Some(7),
        pane: pane.into(),
        with: with.into(),
    }
}

fn move_msg(pane: &str, target: &str, dir: Dir) -> ClientMsg {
    ClientMsg::PaneMove {
        req: Some(8),
        pane: pane.into(),
        to: wheel_proto::MoveTarget::Beside {
            pane: target.into(),
            dir,
        },
    }
}

fn move_to(pane: &str, to: wheel_proto::MoveTarget) -> ClientMsg {
    ClientMsg::PaneMove {
        req: Some(9),
        pane: pane.into(),
        to,
    }
}

fn only_pane(space: &SpaceInfo) -> &str {
    let Node::Pane { id, .. } = &space.root else {
        panic!("{} holds more than one pane", space.id)
    };
    id
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pane_moves_to_another_space_keeping_its_terminal() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let s1 = created(&mut ws, new_space("/tmp")).await;
    let s2 = created(&mut ws, new_space("/")).await;
    let (spaces, _) = layout(&mut ws).await;
    let (a1, b1) = (
        only_pane(&spaces[0]).to_string(),
        only_pane(&spaces[1]).to_string(),
    );
    ok(&mut ws, terminal(&a1)).await;
    let a2 = split(&mut ws, &a1, Dir::Right).await;
    ok(&mut ws, terminal(&a2)).await;
    ok(&mut ws, terminal(&b1)).await;
    let term_a1 = term_of(&layout(&mut ws).await.0[0], &a1).unwrap();

    // Beside: a1 leaves (a1|a2), which collapses to a2; the target space gains a split.
    ok(&mut ws, move_msg(&a1, &b1, Dir::Left)).await;
    let (spaces, terms) = layout(&mut ws).await;
    assert_eq!(shape(&spaces[0].root), a2);
    assert_eq!(shape(&spaces[1].root), format!("({a1}|{b1})"));
    assert_eq!(term_of(&spaces[1], &a1).unwrap(), term_a1);
    assert!(terms.iter().any(|t| t.id == term_a1), "the process stays");
    assert_eq!(spaces[0].id, s1);
    assert_eq!(spaces[1].id, s2);

    // End of a space: a1 goes to the end of s1.
    ok(
        &mut ws,
        move_to(&a1, wheel_proto::MoveTarget::End { space: s1.clone() }),
    )
    .await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(shape(&spaces[0].root), format!("({a2}|{a1})"));
    assert_eq!(shape(&spaces[1].root), b1);
    assert_eq!(term_of(&spaces[0], &a1).unwrap(), term_a1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_space_left_with_no_pane_closes_and_an_empty_target_loses_its_own() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    created(&mut ws, new_space("/")).await;
    let (spaces, _) = layout(&mut ws).await;
    let (a, b) = (
        only_pane(&spaces[0]).to_string(),
        only_pane(&spaces[1]).to_string(),
    );
    ok(&mut ws, terminal(&a)).await;
    let term = term_of(&layout(&mut ws).await.0[0], &a).unwrap();

    // b is the empty pane that fills s2; a replaces it, and s1, left with no pane, closes.
    ok(&mut ws, move_msg(&a, &b, Dir::Right)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces.len(), 1);
    assert_eq!(only_pane(&spaces[0]), a);
    assert_eq!(term_of(&spaces[0], &a).unwrap(), term);
    assert!(
        find_kind(&spaces[0].root, &b).is_none(),
        "the empty pane is gone"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pane_moves_into_a_new_space_after_its_own() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let s1 = created(&mut ws, new_space("/tmp")).await;
    let s2 = created(&mut ws, new_space("/")).await;
    focus_space(&mut ws, &s1).await;
    let (spaces, _) = layout(&mut ws).await;
    let a1 = only_pane(&spaces[0]).to_string();
    ok(&mut ws, terminal(&a1)).await;
    let a2 = split(&mut ws, &a1, Dir::Right).await;
    let term = term_of(&layout(&mut ws).await.0[0], &a1).unwrap();

    ok(
        &mut ws,
        move_to(
            &a1,
            wheel_proto::MoveTarget::NewSpace {
                name: Some(" moved ".into()),
                focus: false,
            },
        ),
    )
    .await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces.len(), 3);
    assert_eq!([&spaces[0].id, &spaces[2].id], [&s1, &s2]);
    assert_eq!(spaces[1].name, "moved");
    assert_eq!(
        spaces[1].first_cwd(),
        Some(resolved("/tmp").as_str()),
        "a pane holds its folder resolved"
    );
    assert_eq!(only_pane(&spaces[1]), a1);
    assert_eq!(term_of(&spaces[1], &a1).unwrap(), term);
    assert_eq!(only_pane(&spaces[0]), a2);

    // Without background the new space shows; with no name it takes the folder's name.
    ok(
        &mut ws,
        move_to(
            &a2,
            wheel_proto::MoveTarget::NewSpace {
                name: None,
                focus: true,
            },
        ),
    )
    .await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces.len(), 3, "the space a2 was the last pane of is gone");
    assert!(spaces.iter().all(|s| s.id != s1));
    assert_eq!(spaces[0].name, "tmp");
    assert_eq!(only_pane(&spaces[0]), a2);

    // Refusals change nothing.
    let before = layout(&mut ws).await.0;
    for bad in [
        move_to(
            &a1,
            wheel_proto::MoveTarget::End {
                space: "s99".into(),
            },
        ),
        move_to(
            &a1,
            wheel_proto::MoveTarget::End {
                space: spaces[1].id.clone(),
            },
        ),
        move_to(
            "p99",
            wheel_proto::MoveTarget::NewSpace {
                name: None,
                focus: true,
            },
        ),
    ] {
        assert!(matches!(call(&mut ws, bad).await, ServerMsg::Error { .. }));
    }
    assert_eq!(layout(&mut ws).await.0, before);
}

async fn focus_space(ws: &mut Ws, space: &str) {
    ok(
        ws,
        ClientMsg::Focus {
            req: Some(5),
            space: Some(space.into()),
            pane: None,
        },
    )
    .await;
}

async fn split(ws: &mut Ws, pane: &str, dir: Dir) -> String {
    created(
        ws,
        ClientMsg::PaneSplit {
            req: Some(3),
            pane: pane.into(),
            dir: Some(dir),
            focus: true,
        site: None,
        },
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn panes_swap_and_move_to_every_side_and_keep_their_shells() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    // p1 | p3 / p4 — p1 on the left, p3 over p4 on the right.
    let p1 = {
        let (spaces, _) = layout(&mut ws).await;
        let Node::Pane { id, .. } = &spaces[0].root else {
            panic!("one pane")
        };
        id.clone()
    };
    ok(&mut ws, terminal(&p1)).await;
    let p3 = split(&mut ws, &p1, Dir::Right).await;
    let p4 = split(&mut ws, &p3, Dir::Down).await;
    let term_before = {
        let (spaces, _) = layout(&mut ws).await;
        term_of(&spaces[0], &p1).unwrap()
    };
    assert_eq!(root_shape(&mut ws).await, format!("({p1}|({p3}/{p4}))"));

    // Swap: positions exchange, the shell goes with its pane.
    ok(&mut ws, swap_msg(&p1, &p4)).await;
    assert_eq!(root_shape(&mut ws).await, format!("({p4}|({p3}/{p1}))"));
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(term_of(&spaces[0], &p1).unwrap(), term_before);
    ok(&mut ws, swap_msg(&p1, &p4)).await;

    // Move out of a split: p4 leaves (p3/p4), which collapses to p3; p4 lands on each side of p1.
    for (dir, want) in [
        (Dir::Left, format!("(({p4}|{p1})|{p3})")),
        (Dir::Right, format!("(({p1}|{p4})|{p3})")),
        (Dir::Up, format!("(({p4}/{p1})|{p3})")),
        (Dir::Down, format!("(({p1}/{p4})|{p3})")),
    ] {
        ok(&mut ws, move_msg(&p4, &p1, dir)).await;
        assert_eq!(root_shape(&mut ws).await, want, "{dir:?}");
        // Put the tree back: p4 beneath p3.
        ok(&mut ws, move_msg(&p4, &p3, Dir::Down)).await;
        assert_eq!(root_shape(&mut ws).await, format!("({p1}|({p3}/{p4}))"));
    }

    // Onto its own sibling: above p3 reverses them, above it again changes nothing.
    ok(&mut ws, move_msg(&p4, &p3, Dir::Up)).await;
    assert_eq!(root_shape(&mut ws).await, format!("({p1}|({p4}/{p3}))"));
    ok(&mut ws, move_msg(&p4, &p3, Dir::Up)).await;
    assert_eq!(root_shape(&mut ws).await, format!("({p1}|({p4}/{p3}))"));
    ok(&mut ws, move_msg(&p4, &p3, Dir::Down)).await;
    assert_eq!(root_shape(&mut ws).await, format!("({p1}|({p3}/{p4}))"));

    // The shell survived every move.
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(term_of(&spaces[0], &p1).unwrap(), term_before);

    // Refusals leave the tree alone.
    for bad in [
        swap_msg(&p1, &p1),
        swap_msg(&p1, "p99"),
        move_msg(&p1, &p1, Dir::Left),
        move_msg(&p1, "p99", Dir::Left),
        move_msg("p99", &p1, Dir::Left),
    ] {
        assert!(matches!(call(&mut ws, bad).await, ServerMsg::Error { .. }));
    }
    assert_eq!(root_shape(&mut ws).await, format!("({p1}|({p3}/{p4}))"));
}

/// Everything `term` prints on a stream of its own, its replay first, read until `marker` appears.
async fn term_text(url: &str, term: &str, marker: &str) -> String {
    let mut stream = common::term_stream(url, TOKEN, &wheel_proto::term_stream_target(term, None, true)).await;
    let mut text = String::new();
    let read = async {
        loop {
            match common::term_next(&mut stream).await {
                common::TermFrame::Bytes(bytes) => {
                    text.push_str(&String::from_utf8_lossy(&bytes));
                    if text.contains(marker) {
                        return;
                    }
                }
                common::TermFrame::Closed => return,
                common::TermFrame::Said(_) => {}
            }
        }
    };
    // The tty echoes a typed command at once, but the shell reads it only when it has started; on
    // a busy machine that takes longer than 2 s, so the wait ends at the marker, not at a guess.
    let _ = tokio::time::timeout(common::HANG, read).await;
    text
}

const AGENT: &str = "11111111-2222-3333-4444-555555555555";

fn saved_terminals(dir: &std::path::Path, panes: serde_json::Value) -> PathBuf {
    let state_file = dir.join("spaces.json");
    let saved = serde_json::json!({
        "spaces": [{
            "id": "s1", "name": "tmp", "cwd": "/tmp", "focus": "p1",
            "root": panes,
        }],
        "next_id": 10,
    });
    std::fs::write(&state_file, saved.to_string()).unwrap();
    state_file
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_holds_the_agent_grant_only_while_an_agent_runs_in_it() {
    let base = std::env::temp_dir().join(format!("wheel-term-grant-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    // A pane holds the resolved path, and macOS's temp directory is behind a symlink.
    let base = std::fs::canonicalize(base).unwrap();
    let (work, claude) = (base.join("work"), base.join("claude-home"));
    let project: String = work.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    std::fs::create_dir_all(claude.join("projects").join(&project)).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(claude.join("projects").join(&project).join(format!("{AGENT}.jsonl")), "{}").unwrap();
    let post = ClientMsg::PluginAction { req: Some(1), pane: "p1".into(), action: "nosuch.post".into(), args: serde_json::Value::Null };
    for (agent, refused) in [
        (Some(serde_json::json!({"name": "claude", "conversation": AGENT, "home": claude.to_string_lossy()})), "pane p1 (an agent's) may not invoke nosuch.post; actions granted to agents: none"),
        (None, "p1 is a terminal pane with no agent running in it, so it may invoke no plugin action"),
    ] {
        let mut root = serde_json::json!({"node": "pane", "id": "p1", "kind": "terminal", "term": "t1", "cwd": work.to_string_lossy()});
        if let Some(agent) = agent {
            root["agent"] = agent;
        }
        let (url, _daemon) = start_daemon(Some(saved_terminals(&base, root))).await;
        let mut ws = connect(&url).await;
        match call(&mut ws, post.clone()).await {
            ServerMsg::Error { message, .. } => assert_eq!(message, refused),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
    common::remove(&base);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_restores_into_its_last_directory_and_resumes_its_agent() {
    let base = std::env::temp_dir().join(format!("wheel-resume-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    // A pane holds the resolved path, and macOS's temp directory is behind a symlink.
    let base = std::fs::canonicalize(base).unwrap();
    let work = base.join("work");
    let gone_dir = base.join("moved-away");
    let claude = base.join("claude-home");
    // Claude Code files an agent under the directory it ran in, every non-alphanumeric
    // character of it turned into `-`.
    let project: String = work
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    std::fs::create_dir_all(claude.join("projects").join(&project)).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(
        claude
            .join("projects")
            .join(&project)
            .join(format!("{AGENT}.jsonl")),
        "{}",
    )
    .unwrap();
    let agent = |agent: &str| serde_json::json!({"name": "claude", "conversation": agent, "home": claude.to_string_lossy()});
    let pane = |id: &str, cwd: &std::path::Path, agent: serde_json::Value| {
        let mut p = serde_json::json!({"node": "pane", "id": id, "kind": "terminal", "term": "t1", "cwd": cwd.to_string_lossy()});
        if !agent.is_null() {
            p["agent"] = agent;
        }
        p
    };
    let split = |id: &str, a: serde_json::Value, b: serde_json::Value| serde_json::json!({"node": "split", "id": id, "axis": "horizontal", "ratio": 0.5, "a": a, "b": b});
    // p1 plain in a directory, p2 running a live agent, p3 an agent the agent has lost, p4 the
    // same live agent again, p5 a directory that has gone.
    let root = split(
        "x1",
        pane("p1", &work, serde_json::Value::Null),
        split(
            "x2",
            pane("p2", &work, agent(AGENT)),
            split(
                "x3",
                pane("p3", &work, agent("99999999-2222-3333-4444-555555555555")),
                split(
                    "x4",
                    pane("p4", &work, agent(AGENT)),
                    pane("p5", &gone_dir, serde_json::Value::Null),
                ),
            ),
        ),
    );
    let state_file = saved_terminals(&base, root);

    let (url, _daemon) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    let (spaces, terms) = layout(&mut ws).await;
    let term = |pane: &str| term_of(&spaces[0], pane).expect("a terminal pane");
    let cwd_of = |pane: &str| {
        let id = term(pane);
        terms.iter().find(|t| t.id == id).unwrap().cwd.clone()
    };
    let work = work.to_string_lossy().to_string();
    for pane in ["p1", "p2", "p3", "p4"] {
        assert_eq!(cwd_of(pane), work, "{pane} opens in its last directory");
    }
    assert_eq!(
        cwd_of("p5"),
        resolved(&std::env::var("HOME").unwrap()),
        "a directory that has gone falls back to home"
    );

    let resume = format!("--resume {AGENT}");
    assert!(term_text(&url, &term("p2"), &resume)
        .await
        .contains(&resume));
    for plain in ["p1", "p3", "p4", "p5"] {
        // The daemon types a resume line while it restores the layout, before it serves anyone,
        // so a line typed now runs after any resume line, and the read ends when its output shows
        // (the typed line itself reads `$((6*7))`, not 42).
        let id = term(plain);
        let mark = format!("restored-{plain}-42");
        common::term_type(&url, TOKEN, &id, format!("echo restored-{plain}-$((6*7))\r").as_bytes()).await;
        let text = term_text(&url, &id, &mark).await;
        assert!(
            text.contains(&mark),
            "{plain} never ran the typed line: {text:?}"
        );
        assert!(
            !text.contains("--resume"),
            "{plain} types no resume command: {text:?}"
        );
    }

    // The pane keeps the agent it resumed and forgets one that could not be.
    let agent_of = |pane: &str| match find_kind(&spaces[0].root, pane) {
        Some(PaneKind::Terminal { agent, .. }) => agent.clone(),
        other => panic!("{pane} is {other:?}"),
    };
    assert_eq!(agent_of("p2").map(|a| a.conversation), Some(AGENT.to_string()));
    for pane in ["p1", "p3", "p4", "p5"] {
        assert_eq!(agent_of(pane), None, "{pane} resumes nothing");
    }
    common::remove(&base);
}

/// The agent in a terminal pane says what it is doing, and the pane and its space follow, the
/// way an agent pane's do. Only a terminal pane takes a report.
#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_pane_follows_what_its_agent_reports() {
    use wheel_proto::{PaneStatus, ReportedStatus};
    let base = std::env::temp_dir().join(format!("wheel-report-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    // A pane holds the resolved path, and macOS's temp directory is behind a symlink.
    let base = std::fs::canonicalize(base).unwrap();
    // A saved agent is kept only while its agent is in the agent's store.
    let work = base.join("work");
    let claude = base.join("claude-home");
    let project: String = work
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    std::fs::create_dir_all(claude.join("projects").join(&project)).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(
        claude
            .join("projects")
            .join(&project)
            .join(format!("{AGENT}.jsonl")),
        "{}",
    )
    .unwrap();
    let root = serde_json::json!({"node": "pane", "id": "p1", "kind": "terminal", "term": "t1",
        "cwd": work.to_string_lossy(),
        "agent": {"name": "claude", "conversation": AGENT, "home": claude.to_string_lossy()}});
    let state_file = saved_terminals(&base, root);
    let (url, _daemon) = start_daemon(Some(state_file)).await;
    let mut watcher = connect(&url).await;
    let mut ws = connect(&url).await;
    let report_why = |status, reason: Option<&str>| ClientMsg::PaneReport {
        req: Some(1),
        pane: "p1".into(),
        status,
        reason: reason.map(str::to_owned),
    };
    let report = |status| report_why(status, None);
    let waiting = |reason: Option<&str>| PaneStatus::NeedsYou {
        waiting: 1,
        reason: reason.map(str::to_owned),
    };
    // A reason is kept for a waiting agent, cut to one line, and dropped for any other status.
    for (reported, why, shown) in [
        (ReportedStatus::Working, Some("not waiting"), PaneStatus::Working { progress: None, note: None, phase: None }),
        (
            ReportedStatus::NeedsYou,
            Some("Bash: make\ntest "),
            waiting(Some("Bash: make test")),
        ),
        (ReportedStatus::NeedsYou, None, waiting(None)),
        (ReportedStatus::Idle, None, PaneStatus::Done),
    ] {
        ok(&mut ws, report_why(reported, why)).await;
        loop {
            if let ServerMsg::StatusChanged {
                pane, space_status, ..
            } = recv(&mut watcher).await
            {
                if pane.as_deref() == Some("p1") {
                    assert_eq!(space_status.as_ref(), Some(&shown), "the space follows its pane");
                    break;
                }
            }
        }
        let (spaces, _) = layout(&mut ws).await;
        assert_eq!(spaces[0].status, Some(shown));
    }
    // A turn that ended after any client last showed the pane is `done`; showing the pane
    // makes it idle, and one that ends while a client shows it never is.
    let space = layout(&mut ws).await.0[0].id.clone();
    let view = |pane: Option<&str>| ClientMsg::View {
        req: Some(40),
        window: "w1".into(),
        session: None,
        space: Some(space.clone()),
        pane: pane.map(str::to_owned),
    };
    let status = |spaces: Vec<wheel_proto::SpaceInfo>| spaces[0].status.clone();
    ok(&mut ws, view(Some("p1"))).await;
    assert_eq!(status(layout(&mut ws).await.0), Some(PaneStatus::Idle), "showing it clears done");
    ok(&mut ws, report(ReportedStatus::Working)).await;
    ok(&mut ws, report(ReportedStatus::Idle)).await;
    assert_eq!(status(layout(&mut ws).await.0), Some(PaneStatus::Idle), "finished while shown");
    ok(&mut ws, view(None)).await;
    assert_eq!(status(layout(&mut ws).await.0), Some(PaneStatus::Idle), "leaving it is not a finish");
    ok(&mut ws, report(ReportedStatus::Working)).await;
    ok(&mut ws, report(ReportedStatus::Idle)).await;
    assert_eq!(status(layout(&mut ws).await.0), Some(PaneStatus::Done), "finished while hidden");
    ok(&mut ws, view(Some("p1"))).await;
    assert_eq!(status(layout(&mut ws).await.0), Some(PaneStatus::Idle));
    // A prompt waiting on the person is answered by their next key, not by the end of the tool
    // call it allows; a focus report or an arrow key is not.
    let (spaces, _) = layout(&mut ws).await;
    let Some(PaneKind::Terminal { term, .. }) = find_kind(&spaces[0].root, "p1") else {
        panic!("p1 is a terminal");
    };
    let term = term.clone();
    let typed = async |data: &[u8]| common::term_type(&url, TOKEN, &term, data).await;
    ok(&mut ws, report(ReportedStatus::NeedsYou)).await;
    typed(b"\x1b[I").await;
    assert_eq!(
        layout(&mut ws).await.0[0].status,
        Some(waiting(None)),
        "a terminal reply leaves the prompt waiting"
    );
    typed(b"\x1b[B").await;
    assert_eq!(
        layout(&mut ws).await.0[0].status,
        Some(waiting(None)),
        "moving the selection leaves the prompt waiting"
    );
    typed(b"\r").await;
    assert_eq!(
        layout(&mut ws).await.0[0].status,
        Some(PaneStatus::Working { progress: None, note: None, phase: None }),
        "answering the prompt is working again"
    );
    ok(&mut ws, report_why(ReportedStatus::NeedsYou, Some("Bash: make"))).await;
    typed(b"\x1b").await;
    assert_eq!(
        layout(&mut ws).await.0[0].status,
        Some(PaneStatus::Idle),
        "Esc refuses the prompt and ends the turn, and the reason goes with it"
    );
    let refused = call(
        &mut ws,
        ClientMsg::PaneReport {
            req: Some(2),
            pane: "p999".into(),
            status: ReportedStatus::Idle,
            reason: None,
        },
    )
    .await;
    assert!(
        matches!(refused, ServerMsg::Error { ref message, .. } if message == "no pane p999"),
        "{refused:?}"
    );
    let context = wheel_proto::ContextUse {
        used: 261_267,
        size: 1_000_000,
    };
    ok(
        &mut ws,
        ClientMsg::PaneReportContext {
            req: Some(3),
            pane: "p1".into(),
            context,
        },
    )
    .await;
    let from_nowhere = call(
        &mut ws,
        ClientMsg::PaneReportConversation {
            req: Some(5),
            pane: "p1".into(),
            conversation: "66666666-7777-8888-9999-000000000000".into(),
            pid: std::process::id(),
        },
    )
    .await;
    assert!(
        matches!(from_nowhere, ServerMsg::Error { ref message, .. } if message.contains("did not send")),
        "a report from a process under no Claude Code is refused: {from_nowhere:?}"
    );
    let refused = call(
        &mut ws,
        ClientMsg::PaneReportConversation {
            req: Some(6),
            pane: "p999".into(),
            conversation: "66666666-7777-8888-9999-000000000000".into(),
            pid: std::process::id(),
        },
    )
    .await;
    assert!(
        matches!(refused, ServerMsg::Error { ref message, .. } if message == "no pane p999"),
        "{refused:?}"
    );
    let refused = call(
        &mut ws,
        ClientMsg::PaneReportContext {
            req: Some(4),
            pane: "p999".into(),
            context,
        },
    )
    .await;
    assert!(
        matches!(refused, ServerMsg::Error { ref message, .. } if message == "no pane p999"),
        "{refused:?}"
    );
    common::remove(&base);
}

/// A raw request with a body to the daemon's HTTP side: the status code and the whole response.
async fn http_put(addr: &str, target: &str, headers: &str, body: &str) -> (u16, String) {
    http_send("PUT", addr, target, headers, body).await
}

async fn http_send(method: &str, addr: &str, target: &str, headers: &str, body: &str) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "{method} {target} HTTP/1.1\r\nHost: {addr}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    (response[9..12].parse().unwrap(), response)
}

/// Read a `.wheel/events` stream until `want` has arrived, and return everything received.
async fn read_events(addr: &str, target: &str, headers: &str, want: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let request = format!("GET {target} HTTP/1.1\r\nHost: {addr}\r\n{headers}\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut seen = String::new();
    let mut buf = [0u8; 1024];
    let deadline = tokio::time::Instant::now() + common::HANG;
    while !seen.contains(want) {
        let n = tokio::time::timeout_at(deadline, stream.read(&mut buf))
            .await
            .unwrap_or_else(|_| panic!("{want:?} never arrived on the stream; got {seen:?}"))
            .unwrap();
        assert!(n > 0, "the stream closed before {want:?}; got {seen:?}");
        seen.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    seen
}

/// A page answers its agent: it writes a value to the pane's state store over HTTP, `artifact_state`
/// reads it back (waiting for a key still unwritten), and a value pushed with `artifact_data`
/// reaches the page's event stream — including a stream opened after the push.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_stores_state_and_receives_pushed_data() {
    let dir = std::env::temp_dir().join(format!("wheel-page-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let site = dir.join("site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.html"), "<p>ask</p>").unwrap();
    register(&dir, "site", std::path::Path::new("site"), "");
    let inst = dir.join("inst");
    std::fs::create_dir_all(&inst).unwrap();
    let (url, _) = start_daemon(Some(inst.join("spaces.json"))).await;
    let addr = url
        .trim_start_matches("ws://")
        .split('/')
        .next()
        .unwrap()
        .to_string();
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&dir.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(10),
            pane: pane.clone(),
            kind: NewPaneKind::Web,
            artifact: Some("site".into()),
            scope: None,
            url: None,
            plugin: None,
        },
    )
    .await;
    let state = |key: Option<&str>, wait_ms: Option<u64>| ClientMsg::ArtifactState {
        req: Some(20),
        pane: pane.clone(),
        key: key.map(str::to_string),
        wait_ms,
    };
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let put = |key: &str| format!("/artifacts/{pane}/.wheel/state/{key}");

    // Nothing is stored yet: all keys read as empty, and a short wait for one times out.
    match call(&mut ws, state(None, None)).await {
        ServerMsg::PageState { values, .. } => assert!(values.is_empty()),
        other => panic!("expected page_state, got {other:?}"),
    }
    match call(&mut ws, state(Some("answer"), Some(200))).await {
        ServerMsg::PageState {
            values, timed_out, ..
        } => {
            assert!(values.is_empty() && timed_out);
        }
        other => panic!("expected page_state, got {other:?}"),
    }

    // A wait started before the write returns the value the write stores.
    let waiting = {
        let url = url.clone();
        let pane = pane.clone();
        tokio::spawn(async move {
            let mut ws2 = connect(&url).await;
            call(
                &mut ws2,
                ClientMsg::ArtifactState {
                    req: Some(21),
                    pane,
                    key: Some("answer".into()),
                    wait_ms: Some(common::HANG.as_millis() as u64),
                },
            )
            .await
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(
        http_put(&addr, &put("answer"), "", "{\"a\":1}").await.0,
        401,
        "no token"
    );
    assert_eq!(
        http_put(&addr, &put("answer"), &bearer, "{\"a\":1}")
            .await
            .0,
        204
    );
    match waiting.await.unwrap() {
        ServerMsg::PageState {
            values, timed_out, ..
        } => {
            assert!(!timed_out);
            assert_eq!(values["answer"], serde_json::json!({"a": 1}));
        }
        other => panic!("expected page_state, got {other:?}"),
    }
    // Bad input is refused and stores nothing.
    assert_eq!(
        http_put(&addr, &put("bad"), &bearer, "not json").await.0,
        400
    );
    assert_eq!(http_put(&addr, &put(".hidden"), &bearer, "1").await.0, 400);
    match call(&mut ws, state(None, None)).await {
        ServerMsg::PageState { values, .. } => {
            assert_eq!(values.keys().collect::<Vec<_>>(), ["answer"]);
        }
        other => panic!("expected page_state, got {other:?}"),
    }
    // The store is a hidden file in the pane's data directory: never served.
    assert!(inst.join("panes").join(&pane).join(".state.json").is_file());
    let (status, _) = http_get(
        &addr,
        &format!("/artifacts/{pane}/data/.state.json"),
        &bearer,
    )
    .await;
    assert_eq!(status, 404);

    // A push reaches an open stream, and a stream opened later gets the latest value first.
    let events = format!("/artifacts/{pane}/.wheel/events");
    let open = {
        let (addr, events, bearer) = (addr.clone(), events.clone(), bearer.clone());
        tokio::spawn(async move {
            read_events(&addr, &events, &bearer, "data: {\"q\":\"first\"}").await
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    ok(
        &mut ws,
        ClientMsg::ArtifactData {
            req: Some(30),
            pane: pane.clone(),
            value: serde_json::json!({"q": "first"}),
        },
    )
    .await;
    open.await.unwrap();
    ok(
        &mut ws,
        ClientMsg::ArtifactData {
            req: Some(31),
            pane: pane.clone(),
            value: serde_json::json!({"q": "latest"}),
        },
    )
    .await;
    let late = read_events(&addr, &events, &bearer, "data: {\"q\":\"latest\"}").await;
    assert!(
        !late.contains("first"),
        "only the latest value is resent: {late}"
    );
    let (status, js) = http_get(
        &addr,
        &format!("/artifacts/{pane}/.wheel/client.js"),
        &bearer,
    )
    .await;
    assert_eq!(status, 200);
    assert!(js.contains("window.wheel"));
    let (status, css) = http_get(
        &addr,
        &format!("/artifacts/{pane}/.wheel/wheel.css"),
        &bearer,
    )
    .await;
    assert_eq!(status, 200);
    assert!(css.contains(".counts"), "the design system's stylesheet is served: {css}");
    let (status, lightbox) = http_get(
        &addr,
        &format!("/artifacts/{pane}/.wheel/lightbox.js"),
        &bearer,
    )
    .await;
    assert_eq!(status, 200);
    assert!(lightbox.contains("window.wheelLightbox"), "the lightbox is served: {lightbox}");
    let (status, _) = http_get(&addr, &format!("/artifacts/{pane}/.wheel/lightbox.js"), "").await;
    assert_ne!(status, 200, "the lightbox needs the token like the rest of .wheel/");
    let (status, _) = http_get(&addr, &format!("/artifacts/{pane}/.wheel/wheel.css"), "").await;
    assert_ne!(status, 200, "the stylesheet needs the token like the rest of .wheel/");
    common::remove(&dir);
}

/// `.wheel/` files come from the folder beside the machine `wheel.toml`: an edit there is served
/// at once and reloads the panes whose pages fetched that file, no other; an update writes the
/// built-in copy back and keeps what it replaced.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_in_the_page_files_folder_reloads_only_the_pages_that_link_the_file() {
    let dir = std::env::temp_dir().join(format!("wheel-page-files-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let site = dir.join("site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.html"), "<p>plain</p>").unwrap();
    register(&dir, "site", std::path::Path::new("site"), "");
    let inst = dir.join("inst");
    std::fs::create_dir_all(&inst).unwrap();
    let (url, _daemon) = start_daemon(Some(inst.join("spaces.json"))).await;
    let addr = url.trim_start_matches("ws://").split('/').next().unwrap().to_string();
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&dir.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let styled = first_pane(&spaces[0].root);
    let scripted = split(&mut ws, &styled, Dir::Right).await;
    for pane in [&styled, &scripted] {
        ok(
            &mut ws,
            ClientMsg::PaneSetKind {
                files: None,
                home: None,
                req: Some(10),
                pane: pane.clone(),
                kind: NewPaneKind::Web,
                artifact: Some("site".into()),
                scope: None,
                url: None,
                plugin: None,
            },
        )
        .await;
    }
    let folder = inst.join("page-files");
    let css = format!("/artifacts/{styled}/.wheel/wheel.css");
    assert_eq!(http_get(&addr, &css, &bearer).await.0, 200);
    let (status, _) = http_get(&addr, &format!("/artifacts/{scripted}/.wheel/client.js"), &bearer).await;
    assert_eq!(status, 200);
    let (status, _) = http_get(&addr, &format!("/artifacts/{styled}/.wheel/nosuch.css"), &bearer).await;
    assert_eq!(status, 404);
    // A page that links nothing is served as it is on disk.
    let (_, page) = http_get(&addr, &format!("/artifacts/{styled}/"), &bearer).await;
    assert!(page.ends_with("\r\n\r\n<p>plain</p>"), "{page}");

    // A pane's own folder watch can reload it once for the files just written: let that pass.
    while tokio::time::timeout(Duration::from_secs(3), recv(&mut ws)).await.is_ok() {}
    std::fs::write(folder.join("wheel.css"), "body { color: red }").unwrap();
    let mut reloaded = Vec::new();
    // Every reload of the edit arrives together; a second of quiet ends the wait.
    while let Ok(msg) = tokio::time::timeout(if reloaded.is_empty() { common::HANG } else { Duration::from_secs(1) }, recv(&mut ws)).await {
        if let ServerMsg::PaneReload { pane, .. } = msg {
            reloaded.push(pane);
        }
    }
    assert_eq!(reloaded, [styled.clone()]);
    let (_, body) = http_get(&addr, &css, &bearer).await;
    assert!(body.ends_with("body { color: red }"), "{body}");

    // Showing the same artifact again leaves the client's page loaded, so it is still reloaded.
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(12),
            pane: styled.clone(),
            kind: NewPaneKind::Web,
            artifact: Some("site".into()),
            scope: None,
            url: None,
            plugin: None,
        },
    )
    .await;
    while tokio::time::timeout(Duration::from_secs(3), recv(&mut ws)).await.is_ok() {}
    std::fs::write(folder.join("wheel.css"), "body { color: blue }").unwrap();
    assert_eq!(reloads(&mut ws).await, [styled.clone()], "after the same artifact was set again");

    // A deleted file comes back from the built-in copy.
    std::fs::remove_file(folder.join("wheel.css")).unwrap();
    assert_eq!(reloads(&mut ws).await, [styled.clone()], "after the file was deleted");
    assert!(std::fs::read_to_string(folder.join("wheel.css")).unwrap().contains(".counts"));
    assert_eq!(http_get(&addr, &css, &bearer).await.0, 200);

    // A link out of the folder is followed, and an edit to what it leads to reloads the page.
    let mine = dir.join(".mine/wheel.css");
    std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
    std::fs::write(&mine, "body { color: green }").unwrap();
    std::fs::remove_file(folder.join("wheel.css")).unwrap();
    std::os::unix::fs::symlink(&mine, folder.join("wheel.css")).unwrap();
    assert_eq!(reloads(&mut ws).await, [styled.clone()], "after the file became a link");
    let (status, body) = http_get(&addr, &css, &bearer).await;
    assert_eq!(status, 200);
    assert!(body.ends_with("body { color: green }"), "{body}");
    std::fs::write(&mine, "body { color: teal }").unwrap();
    assert_eq!(reloads(&mut ws).await, [styled.clone()], "after the linked file changed");

    let files = match call(&mut ws, ClientMsg::PageFiles { req: Some(11), update: true }).await {
        ServerMsg::PageFiles { files, .. } => files,
        other => panic!("expected page_files, got {other:?}"),
    };
    assert_eq!(files.files, ["wheel.css"]);
    let kept = std::path::Path::new(&files.replaced.unwrap()).join("wheel.css");
    assert_eq!(std::fs::read_to_string(kept).unwrap(), "body { color: teal }");
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "body { color: teal }", "the person's file stays");
    assert!(!folder.join("wheel.css").is_symlink());
    assert!(std::fs::read_to_string(folder.join("wheel.css")).unwrap().contains(".counts"));
    common::remove(&dir);
}

/// The panes told to reload by one change: a second of quiet ends the wait.
async fn reloads(ws: &mut Ws) -> Vec<String> {
    let mut reloaded = Vec::new();
    while let Ok(msg) = tokio::time::timeout(if reloaded.is_empty() { common::HANG } else { Duration::from_secs(1) }, recv(ws)).await {
        if let ServerMsg::PaneReload { pane, .. } = msg {
            reloaded.push(pane);
        }
    }
    reloaded
}

/// `.wheel/open`, what `.wheel/links.js` sends for a link to a file in the page's folder: the file
/// opens in a new browser pane as a file page, the page's own pane stays, and a path the page does
/// not serve opens nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_opens_a_file_of_its_folder_in_a_browser_pane() {
    let dir = std::env::temp_dir().join(format!("wheel-page-open-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let site = dir.join("site");
    std::fs::create_dir_all(site.join("sub")).unwrap();
    std::fs::write(site.join("index.html"), "<a href=\"sub/a b.txt\">notes</a>").unwrap();
    std::fs::write(site.join("sub/a b.txt"), "notes").unwrap();
    std::fs::write(site.join(".env"), "SECRET=1").unwrap();
    std::fs::write(dir.join("outside.txt"), "outside").unwrap();
    std::fs::write(site.join("other.html"), "<script>1</script>").unwrap();
    std::fs::create_dir_all(site.join(".git")).unwrap();
    std::fs::write(site.join(".git/x.txt"), "hidden").unwrap();
    std::os::unix::fs::symlink(dir.join("outside.txt"), site.join("out.txt")).unwrap();
    register(&dir, "site", std::path::Path::new("site"), "");
    let inst = dir.join("inst");
    std::fs::create_dir_all(&inst).unwrap();
    let (url, _) = start_daemon(Some(inst.join("spaces.json"))).await;
    let addr = url.trim_start_matches("ws://").split('/').next().unwrap().to_string();
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&dir.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(10),
            pane: pane.clone(),
            kind: NewPaneKind::Web,
            artifact: Some("site".into()),
            scope: None,
            url: None,
            plugin: None,
        },
    )
    .await;
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let (status, links) = http_get(&addr, &format!("/artifacts/{pane}/.wheel/links.js"), &bearer).await;
    assert_eq!(status, 200);
    assert!(links.contains("window.wheelLinks"), "links.js is served: {links}");
    let (status, _) = http_get(&addr, &format!("/artifacts/{pane}/.wheel/links.js"), "").await;
    assert_ne!(status, 200, "links.js needs the token like the rest of .wheel/");

    let open = |path: &str| serde_json::json!({ "path": path }).to_string();
    let target = format!("/artifacts/{pane}/.wheel/open");
    let (status, _) = http_send("POST", &addr, &target, "", &open("sub/a b.txt")).await;
    assert_ne!(status, 200, "opening needs the token");
    let refused = ["missing.txt", ".env", ".git/x.txt", "out.txt", "../outside.txt", "/etc/passwd", "sub/../../outside.txt"];
    for refused in refused {
        let (status, body) = http_send("POST", &addr, &target, &bearer, &open(refused)).await;
        assert_eq!(status, 400, "{refused:?} opened: {body}");
    }
    // A file page reads the whole disk, so a file that can run script stays in the page's pane.
    for script in ["other.html", ""] {
        let (status, body) = http_send("POST", &addr, &target, &bearer, &open(script)).await;
        assert_eq!(status, 415, "{script:?}: {body}");
    }
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(first_pane(&spaces[0].root), pane, "a refused open adds no pane");
    assert!(matches!(spaces[0].root, Node::Pane { .. }), "a refused open adds no pane: {:?}", spaces[0].root);

    let (status, body) = http_send("POST", &addr, &target, &bearer, &open("sub/a b.txt")).await;
    assert_eq!(status, 200, "{body}");
    let reply: serde_json::Value = serde_json::from_str(body.rsplit("\r\n\r\n").next().unwrap()).unwrap();
    let opened = reply["pane"].as_str().unwrap().to_string();
    assert_ne!(opened, pane);
    let (spaces, _) = layout(&mut ws).await;
    let file = site.canonicalize().unwrap().join("sub/a b.txt");
    assert_eq!(
        browser_url(&spaces[0], &opened),
        url::Url::from_file_path(&file).unwrap().to_string(),
        "the file opens as a file page"
    );
    assert!(browser_url(&spaces[0], &opened).ends_with("/sub/a%20b.txt"));
    assert!(
        matches!(kind_of(&spaces[0], &pane), Some(PaneKind::Web { .. })),
        "the page that asked stays"
    );
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn dir_list_names_subfolders_and_says_why_it_cannot() {
    use std::os::unix::fs::PermissionsExt;
    let base = std::env::temp_dir().join(format!("wheel-dirlist-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for sub in ["beta", "alpha", ".hidden/inner", ".hidden/.deep", "locked"] {
        std::fs::create_dir_all(base.join(sub)).unwrap();
    }
    std::fs::write(base.join("file.txt"), "not a folder").unwrap();
    std::fs::set_permissions(base.join("locked"), std::fs::Permissions::from_mode(0o000)).unwrap();

    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let list = |path: String| ClientMsg::DirList { req: Some(5), path };
    let reply = |msg: ServerMsg| match msg {
        ServerMsg::DirList {
            path, dirs, error, ..
        } => (path, dirs, error),
        other => panic!("expected dir_list, got {other:?}"),
    };
    let base_str = base.to_string_lossy().into_owned();

    // Sorted by name, files and the hidden folder left out.
    let (path, dirs, error) = reply(call(&mut ws, list(base_str.clone())).await);
    assert_eq!((path.as_str(), error), (base_str.as_str(), None));
    let names: Vec<String> = dirs.into_iter().map(|d| d.name).collect();
    assert_eq!(names, ["alpha", "beta", "locked"]);

    // A path that names a hidden folder lists its hidden children too.
    let hidden = format!("{base_str}/.hidden");
    let (_, dirs, _) = reply(call(&mut ws, list(hidden)).await);
    let names: Vec<_> = dirs.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, [".deep", "inner"]);

    // Missing folder, a file, and an unreadable folder each get their reason.
    let missing = format!("{base_str}/no/such");
    let (path, dirs, error) = reply(call(&mut ws, list(missing.clone())).await);
    assert_eq!(
        (path, dirs.len(), error),
        (missing.clone(), 0, Some(format!("no folder at {missing}")))
    );
    let file = format!("{base_str}/file.txt");
    let (_, _, error) = reply(call(&mut ws, list(file.clone())).await);
    assert_eq!(error, Some(format!("no folder at {file}")));
    let (_, _, error) = reply(call(&mut ws, list(format!("{base_str}/locked"))).await);
    assert_eq!(error.as_deref(), Some("permission denied"));

    // `~` expands to the daemon user's home.
    let home = std::env::var("HOME").unwrap();
    let (path, _, _) = reply(call(&mut ws, list("~".into())).await);
    assert_eq!(path, home);

    std::fs::set_permissions(base.join("locked"), std::fs::Permissions::from_mode(0o755)).unwrap();
    common::remove(&base);
}

#[tokio::test(flavor = "multi_thread")]
async fn get_file_serves_media_bytes_by_range_and_version_and_refuses_the_rest() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let base = std::env::temp_dir().join(format!("wheel-getfile-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let png = [0x89u8, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 9, 8, 7];
    std::fs::write(base.join("a shot.png"), png).unwrap();
    std::fs::write(base.join("notes.txt"), "hello").unwrap();
    let cwd = base.to_string_lossy().into_owned();

    let (url, _) = start_daemon(None).await;
    let (address, token) = url.trim_start_matches("ws://").split_once("/ws?token=").unwrap();
    let get = |name: &str, token: &str, extra: &str| {
        let request = format!(
            "GET /file?path={name}&cwd={cwd} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\n{extra}Connection: close\r\n\r\n"
        );
        let address = address.to_string();
        async move {
            let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut reply = Vec::new();
            stream.read_to_end(&mut reply).await.unwrap();
            let split = reply.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let head = String::from_utf8_lossy(&reply[..split]).to_ascii_lowercase();
            (head, reply[split + 4..].to_vec())
        }
    };
    let (head, body) = get("a%20shot.png", token, "").await;
    assert!(head.starts_with("http/1.1 200"), "{head}");
    assert!(head.contains("content-type: image/png") && head.contains("a%20shot.png"), "{head}");
    assert_eq!(body, png);
    let tag = head.lines().find_map(|l| l.strip_prefix("etag: ")).unwrap().to_string();
    let (head, body) = get("a%20shot.png", token, &format!("If-None-Match: {tag}\r\n")).await;
    assert!(head.starts_with("http/1.1 304") && body.is_empty(), "{head}");
    let (head, body) = get("a%20shot.png", token, "Range: bytes=1-3\r\n").await;
    assert!(head.starts_with("http/1.1 206"), "{head}");
    assert_eq!(body, b"PNG");
    assert!(get("notes.txt", token, "").await.0.starts_with("http/1.1 415"));
    assert!(get("gone.png", token, "").await.0.starts_with("http/1.1 404"));
    assert!(get("a%20shot.png", "wrong", "").await.0.starts_with("http/1.1 401"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_opened_in_another_app_is_read_whole_saved_back_and_streamed_from_a_signed_link() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let base = std::env::temp_dir().join(format!("wheel-openfile-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(base.join("notes.txt"), "hello").unwrap();
    std::fs::write(base.join("clip.mp4"), b"0123456789").unwrap();
    let dir = resolved(&base.to_string_lossy());
    let (url, _daemon) = start_daemon(None).await;
    let (address, token) = url.trim_start_matches("ws://").split_once("/ws?token=").unwrap();
    let send = |head: String, body: &'static [u8]| {
        let address = address.to_string();
        async move {
            let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
            stream.write_all(head.as_bytes()).await.unwrap();
            stream.write_all(body).await.unwrap();
            let mut reply = Vec::new();
            stream.read_to_end(&mut reply).await.unwrap();
            let split = reply.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            (String::from_utf8_lossy(&reply[..split]).to_ascii_lowercase(), reply[split + 4..].to_vec())
        }
    };
    let ask = |method: &str, target: &str, extra: &str, length: usize| {
        format!("{method} {target} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nContent-Length: {length}\r\n{extra}Connection: close\r\n\r\n")
    };
    let notes = format!("{dir}/notes.txt").replace(' ', "%20");

    // Any file, not only a picture, with any=1.
    let (head, body) = send(ask("GET", &format!("/file?path={notes}&any=1"), "", 0), b"").await;
    assert!(head.starts_with("http/1.1 200"), "{head}");
    assert_eq!(body, b"hello");
    let tag = head.lines().find_map(|l| l.strip_prefix("etag: ")).unwrap().to_string();

    // A save back by absolute path needs the version read, and only rewrites a file that exists.
    let (head, _) = send(ask("PUT", &format!("/file?path={notes}"), "", 3), b"new").await;
    assert!(head.starts_with("http/1.1 428"), "no If-Match: {head}");
    let (head, _) = send(ask("PUT", &format!("/file?path={notes}"), &format!("If-Match: {tag}\r\n"), 3), b"new").await;
    assert!(head.starts_with("http/1.1 2"), "{head}");
    assert_eq!(std::fs::read_to_string(base.join("notes.txt")).unwrap(), "new");
    let (head, _) = send(ask("PUT", &format!("/file?path={notes}"), &format!("If-Match: {tag}\r\n"), 3), b"old").await;
    assert!(head.starts_with("http/1.1 412"), "a stale version: {head}");
    let (head, _) = send(ask("PUT", "/file?path=relative.txt", "If-Match: *\r\n", 1), b"x").await;
    assert!(head.starts_with("http/1.1 400"), "{head}");
    let (head, _) = send(ask("PUT", &format!("/file?path={dir}/none.txt").replace(' ', "%20"), "If-Match: *\r\n", 1), b"x").await;
    assert!(head.starts_with("http/1.1 404"), "{head}");

    // A signed link streams with no token, by range.
    let (head, body) = send(ask("POST", &format!("/file/link?path={dir}/clip.mp4&any=1").replace(' ', "%20"), "", 0), b"").await;
    assert!(head.starts_with("http/1.1 200"), "{head}");
    let link = String::from_utf8(body).unwrap();
    assert!(link.starts_with("/file/link/") && link.ends_with("/clip.mp4"), "{link}");
    let plain = |target: &str, extra: &str| format!("GET {target} HTTP/1.1\r\nHost: {address}\r\n{extra}Connection: close\r\n\r\n");
    let (head, body) = send(plain(&link, "Range: bytes=2-4\r\n"), b"").await;
    assert!(head.starts_with("http/1.1 206"), "{head}");
    assert_eq!(body, b"234");
    assert!(send(plain("/file/link/0000/clip.mp4", ""), b"").await.0.starts_with("http/1.1 404"));
    let (head, _) = send(format!("POST /file/link?path={notes}&any=1 HTTP/1.1\r\nHost: {address}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"), b"").await;
    assert!(head.starts_with("http/1.1 401"), "signing needs the token: {head}");
    common::remove(&base);
}

#[tokio::test(flavor = "multi_thread")]
async fn pane_open_makes_a_files_pane_and_fs_set_root_moves_its_folder() {
    let base = std::env::temp_dir().join(format!("wheel-filesroot-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("root/src")).unwrap();
    std::fs::write(base.join("root/notes.txt"), "one").unwrap();
    let real_base = resolved(&base.to_string_lossy());
    let real_root = format!("{real_base}/root");

    let (url, _daemon) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&base.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let first = first_pane(&spaces[0].root);

    // One request splits and shows the folder, a relative path read against the pane's directory.
    let open = |files| ClientMsg::PaneOpen { reuse: false,
        files,
        req: Some(3),
        pane: first.clone(),
        dir: Some(Dir::Right),
        url: None,
        home: None,
        artifact: None,
        scope: None,
        focus: false,
        site: None,
    };
    let ServerMsg::Created { id: pane, .. } = call(&mut ws, open(Some(wheel_proto::FilesPath::Browse("root".into())))).await else {
        panic!("pane_open files")
    };
    macro_rules! shows {
        () => {{
            let (spaces, _) = layout(&mut ws).await;
            wheeld::spaces::find_pane(&spaces[0].root, &pane).cloned()
        }};
    }
    let kind = shows!();
    assert!(matches!(&kind, Some(PaneKind::Files { root, file: None, .. }) if *root == real_root), "{kind:?}");
    assert!(matches!(call(&mut ws, open(None)).await, ServerMsg::Error { .. }), "pane_open needs one of url, artifact, files");

    let set_root = |path: &str| ClientMsg::FsSetRoot { req: Some(4), pane: pane.clone(), path: path.into() };
    // Up one folder, then a typed absolute path back down.
    ok(&mut ws, set_root("..")).await;
    let kind = shows!();
    assert!(matches!(&kind, Some(PaneKind::Files { root, .. }) if *root == real_base), "{kind:?}");
    ok(&mut ws, set_root(&format!("{real_root}/src"))).await;
    let kind = shows!();
    assert!(matches!(&kind, Some(PaneKind::Files { root, file: None, .. }) if *root == format!("{real_root}/src")), "{kind:?}");

    // A missing path and a file leave the root alone.
    for bad in ["nope", &format!("{real_root}/notes.txt")] {
        assert!(matches!(call(&mut ws, set_root(bad)).await, ServerMsg::Error { .. }), "{bad}");
    }
    let kind = shows!();
    assert!(matches!(&kind, Some(PaneKind::Files { root, .. }) if *root == format!("{real_root}/src")), "{kind:?}");

    // A pane a client reports unsaved edits in keeps its root until they are gone.
    ok(&mut ws, ClientMsg::PanesDirty { req: Some(5), panes: vec![pane.clone()] }).await;
    let reply = call(&mut ws, set_root("..")).await;
    assert!(matches!(&reply, ServerMsg::Error { message, .. } if message.contains("unsaved")), "{reply:?}");
    ok(&mut ws, ClientMsg::PanesDirty { req: Some(6), panes: vec![] }).await;
    ok(&mut ws, set_root("..")).await;

    // A pane opened with a fixed folder refuses to change it.
    let ServerMsg::Created { id: fixed, .. } = call(&mut ws, open(Some(wheel_proto::FilesPath::Dir("root".into())))).await else {
        panic!("pane_open fixed files")
    };
    let reply = call(&mut ws, ClientMsg::FsSetRoot { req: Some(7), pane: fixed, path: "..".into() }).await;
    assert!(matches!(&reply, ServerMsg::Error { message, .. } if message.contains("fixed")), "{reply:?}");
    common::remove(&base);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_file_link_reuses_a_files_pane_unless_it_holds_unsaved_edits() {
    let base = std::env::temp_dir().join(format!("wheel-filelink-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("src")).unwrap();
    std::fs::write(base.join("a.txt"), "a").unwrap();
    std::fs::write(base.join("src/b.txt"), "b").unwrap();
    std::os::unix::fs::symlink(base.join("src"), base.join("linked")).unwrap();
    let real = resolved(&base.to_string_lossy());

    let (url, _daemon) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&base.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let chat = first_pane(&spaces[0].root);
    let click = |path: &str| ClientMsg::PaneOpen {
        files: Some(wheel_proto::FilesPath::File(path.into())),
        reuse: true,
        req: Some(3),
        pane: chat.clone(),
        dir: Some(Dir::Right),
        url: None,
        home: None,
        artifact: None,
        scope: None,
        focus: false,
        site: None,
    };
    macro_rules! clicked {
        ($path:expr) => {{
            let ServerMsg::Created { id, file, .. } = call(&mut ws, click($path)).await else { panic!("{}", $path) };
            (id, file)
        }};
    }

    // The reply names the file as resolved, whatever way the link wrote it.
    let (pane, file) = clicked!("./a.txt");
    assert_eq!(file, Some(format!("{real}/a.txt")));
    assert_eq!(clicked!("a.txt"), (pane.clone(), file));
    assert_eq!(clicked!("linked/b.txt"), (pane.clone(), Some(format!("{real}/src/b.txt"))));

    // Unsaved edits keep the pane on its file; a link to that same file still lands there.
    ok(&mut ws, ClientMsg::PanesDirty { req: Some(4), panes: vec![pane.clone()] }).await;
    assert_eq!(clicked!("src/b.txt").0, pane);
    assert_ne!(clicked!("a.txt").0, pane);

    // A folder and a missing file open a browser pane.
    for path in ["src", "nope.txt"] {
        let (other, file) = clicked!(path);
        assert_eq!(file, None, "{path}");
        let (spaces, _) = layout(&mut ws).await;
        let kind = wheeld::spaces::find_pane(&spaces[0].root, &other).cloned();
        assert!(matches!(kind, Some(PaneKind::Browser { .. })), "{path}: {kind:?}");
    }
    common::remove(&base);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_files_pane_lists_reads_writes_and_watches_its_folder_and_nothing_outside_it() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let base = std::env::temp_dir().join(format!("wheel-filespane-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("root");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(root.join("notes.txt"), "one").unwrap();
    std::fs::write(base.join("secret.txt"), "outside").unwrap();
    std::os::unix::fs::symlink(base.join("secret.txt"), root.join("leak.txt")).unwrap();
    let real_root = resolved(&root.to_string_lossy());

    let (url, _daemon) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&base.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    let set = |files: Option<wheel_proto::FilesPath>| ClientMsg::PaneSetKind {
        files,
        home: None,
        req: Some(3),
        pane: pane.clone(),
        kind: NewPaneKind::Files,
        artifact: None,
        scope: None,
        url: None,
        plugin: None,
    };
    // A relative folder reads against the space's directory.
    ok(&mut ws, set(Some(wheel_proto::FilesPath::Dir("root".into())))).await;
    let (spaces, _) = layout(&mut ws).await;
    let kind = wheeld::spaces::find_pane(&spaces[0].root, &pane).cloned();
    assert!(
        matches!(&kind, Some(PaneKind::Files { root, file: None, .. }) if *root == real_root),
        "{kind:?}"
    );
    assert!(matches!(call(&mut ws, set(None)).await, ServerMsg::Error { .. }), "a files pane needs files");
    assert!(
        matches!(call(&mut ws, set(Some(wheel_proto::FilesPath::Dir("root/notes.txt".into())))).await, ServerMsg::Error { .. }),
        "dir must name a folder"
    );

    // The listing: folders first, the symlink out of the folder left out.
    let list = |path: &str| ClientMsg::FsList { req: Some(4), pane: pane.clone(), path: path.into() };
    let ServerMsg::FsList { entries, error: None, .. } = call(&mut ws, list("")).await else { panic!("fs_list") };
    let names: Vec<(&str, wheel_proto::FsKind)> = entries.iter().map(|e| (e.name.as_str(), e.kind)).collect();
    assert_eq!(names, [("src", wheel_proto::FsKind::Dir), ("notes.txt", wheel_proto::FsKind::File)]);
    assert_eq!(entries[1].size, 3);
    let ServerMsg::FsList { entries, .. } = call(&mut ws, list("src")).await else { panic!("fs_list src") };
    assert_eq!(entries[0].name, "main.rs");
    let ServerMsg::FsList { error, entries, .. } = call(&mut ws, list("..")).await else { panic!("fs_list ..") };
    assert!(entries.is_empty() && error.is_some_and(|e| e.contains("outside")));

    ok(&mut ws, ClientMsg::FsWatch { req: Some(5), pane: pane.clone() }).await;

    let (address, token) = url.trim_start_matches("ws://").split_once("/ws?token=").unwrap();
    let http = |method: &str, path: &str, extra: String, body: &str| {
        let request = format!(
            "{method} /file?pane={pane}&path={path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let address = address.to_string();
        async move {
            let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut reply = Vec::new();
            stream.read_to_end(&mut reply).await.unwrap();
            let split = reply.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let head = String::from_utf8_lossy(&reply[..split]).to_ascii_lowercase();
            (head, String::from_utf8_lossy(&reply[split + 4..]).into_owned())
        }
    };
    let tag_of = |head: &str| head.lines().find_map(|l| l.strip_prefix("etag: ")).unwrap().to_string();
    let (head, body) = http("GET", "src/main.rs", String::new(), "").await;
    assert!(head.starts_with("http/1.1 200"), "any file, not only media: {head}");
    assert_eq!(body, "fn main() {}\n");
    let (head, body) = http("GET", "notes.txt", String::new(), "").await;
    assert_eq!(body, "one");
    let read = tag_of(&head);

    // A write with the version read lands and answers the new version; the old one is now stale.
    let (head, _) = http("PUT", "notes.txt", format!("If-Match: {read}\r\n"), "two").await;
    assert!(head.starts_with("http/1.1 200"), "{head}");
    let written = tag_of(&head);
    assert_ne!(written, read);
    assert_eq!(std::fs::read_to_string(root.join("notes.txt")).unwrap(), "two");
    let (head, _) = http("PUT", "notes.txt", format!("If-Match: {read}\r\n"), "three").await;
    assert!(head.starts_with("http/1.1 412"), "{head}");
    assert_eq!(std::fs::read_to_string(root.join("notes.txt")).unwrap(), "two");
    let (head, _) = http("PUT", "notes.txt", String::new(), "three").await;
    assert!(head.starts_with("http/1.1 428"), "an existing file needs If-Match: {head}");
    let (head, _) = http("PUT", "src/new.rs", String::new(), "new").await;
    assert!(head.starts_with("http/1.1 201"), "{head}");

    // Nothing outside the folder, by `..` or by a symlink, read or written.
    for path in ["../secret.txt", "leak.txt", "%2Fetc%2Fhosts"] {
        let (head, _) = http("GET", path, String::new(), "").await;
        assert!(head.starts_with("http/1.1 403"), "{path}: {head}");
    }
    let (head, _) = http("PUT", "leak.txt", "If-Match: *\r\n".into(), "x").await;
    assert!(head.starts_with("http/1.1 403"), "{head}");
    let (head, _) = http("PUT", "../made.txt", String::new(), "x").await;
    assert!(head.starts_with("http/1.1 403"), "{head}");
    assert_eq!(std::fs::read_to_string(base.join("secret.txt")).unwrap(), "outside");
    assert!(!base.join("made.txt").exists());

    // A write from outside wheeld reaches the watching connection as `fs_changed`.
    std::fs::write(root.join("src/main.rs"), "fn main() { changed() }\n").unwrap();
    let paths = tokio::time::timeout(common::HANG, async {
        loop {
            if let ServerMsg::FsChanged { pane: changed, paths } = recv(&mut ws).await {
                assert_eq!(changed, pane);
                if paths.iter().any(|p| p == "src/main.rs") {
                    return paths;
                }
            }
        }
    })
    .await
    .expect("fs_changed for src/main.rs");
    assert!(paths.iter().all(|p| !p.starts_with('/')), "{paths:?}");

    // One file: its folder is the pane's root, and the file is named.
    ok(
        &mut ws,
        set(Some(wheel_proto::FilesPath::File(format!(
            "{real_root}/src/main.rs"
        )))),
    )
    .await;
    let (spaces, _) = layout(&mut ws).await;
    let kind = wheeld::spaces::find_pane(&spaces[0].root, &pane).cloned();
    let want = format!("{real_root}/src/main.rs");
    assert!(matches!(&kind, Some(PaneKind::Files { file: Some(f), .. }) if *f == want), "{kind:?}");
    // Watched again on its new folder, `root/src`, the paths are read against that folder.
    ok(&mut ws, ClientMsg::FsWatch { req: Some(6), pane: pane.clone() }).await;
    std::fs::write(root.join("src/main.rs"), "fn main() { again() }\n").unwrap();
    tokio::time::timeout(common::HANG, async {
        loop {
            if let ServerMsg::FsChanged { paths, .. } = recv(&mut ws).await {
                if paths.iter().any(|p| p == "main.rs") {
                    return;
                }
                assert!(paths.iter().all(|p| p != "src/main.rs"), "an event read against the old folder: {paths:?}");
            }
        }
    })
    .await
    .expect("fs_changed for main.rs in the new folder");

    // A watch whose pane left its folder ends with that layout change; watched again after the
    // pane comes back, the folder reports again, and a one-file pane hears nothing below its folder.
    ok(
        &mut ws,
        set(Some(wheel_proto::FilesPath::Dir(real_root.clone()))),
    )
    .await;
    ok(
        &mut ws,
        set(Some(wheel_proto::FilesPath::File(format!(
            "{real_root}/src/main.rs"
        )))),
    )
    .await;
    ok(
        &mut ws,
        ClientMsg::FsWatch {
            req: Some(7),
            pane: pane.clone(),
        },
    )
    .await;
    std::fs::create_dir_all(root.join("src/deep")).unwrap();
    std::fs::write(root.join("src/deep/x.rs"), "x").unwrap();
    std::fs::write(root.join("src/main.rs"), "fn main() { back() }\n").unwrap();
    tokio::time::timeout(common::HANG, async {
        loop {
            if let ServerMsg::FsChanged { paths, .. } = recv(&mut ws).await {
                assert!(paths.iter().all(|p| !p.starts_with("deep/")), "a one-file pane watches below its folder: {paths:?}");
                if paths.iter().any(|p| p == "main.rs") {
                    return;
                }
            }
        }
    })
    .await
    .expect("fs_changed for main.rs after the pane came back");
    common::remove(&base);
}

#[tokio::test(flavor = "multi_thread")]
async fn file_peek_reads_lines_around_one_and_pane_open_shows_a_page_beside_a_pane() {
    let base = std::env::temp_dir().join(format!("wheel-filepeek-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("sub")).unwrap();
    let body: String = (1..=40).map(|n| format!("row {n}\n")).collect();
    std::fs::write(base.join("sub/notes.txt"), body).unwrap();
    let cwd = base.to_string_lossy().into_owned();

    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let peek = |path: &str, line: Option<u32>| ClientMsg::FilePeek {
        req: Some(7),
        path: path.into(),
        cwd: Some(cwd.clone()),
        line,
        context: Some(2),
    };
    let reply = |msg: ServerMsg| match msg {
        ServerMsg::FilePeek {
            path,
            found,
            start,
            lines,
            ..
        } => (path, found, start, lines),
        other => panic!("expected file_peek, got {other:?}"),
    };
    // A relative path reads against the cwd; the lines are the wanted one and two each side.
    let (path, found, start, lines) = reply(call(&mut ws, peek("sub/notes.txt", Some(20))).await);
    assert!(found && path.ends_with("/sub/notes.txt"), "{path}");
    assert_eq!(start, 18);
    assert_eq!(lines, ["row 18", "row 19", "row 20", "row 21", "row 22"]);
    // A path that is not there is a plain `found: false`, not an error.
    let (_, found, _, lines) = reply(call(&mut ws, peek("sub/none.txt", None)).await);
    assert!(!found && lines.is_empty());

    // `pane_open` splits and shows the page in the new pane; a refusal leaves no empty pane.
    created(&mut ws, new_space(&cwd)).await;
    let (spaces, _) = layout(&mut ws).await;
    let first = first_pane(&spaces[0].root);
    let open = |url: Option<&str>, artifact: Option<&str>| ClientMsg::PaneOpen { reuse: false, files: None,
        home: None,
        req: Some(8),
        pane: first.clone(),
        dir: Some(Dir::Right),
        url: url.map(Into::into),
        artifact: artifact.map(Into::into),
        scope: None,
        focus: true,
        site: None,
    };
    let beside = created(&mut ws, open(Some("https://example.com/"), None)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(browser_url(&spaces[0], &beside), "https://example.com/");
    let count = |space: &SpaceInfo| {
        serde_json::to_string(&space.root)
            .unwrap()
            .matches("\"node\":\"pane\"")
            .count()
    };
    assert_eq!(count(&spaces[0]), 2);
    assert!(matches!(
        call(&mut ws, open(None, Some("no-such-artifact"))).await,
        ServerMsg::Error { .. }
    ));
    assert!(matches!(
        call(&mut ws, open(None, None)).await,
        ServerMsg::Error { .. }
    ));
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(count(&spaces[0]), 2, "a refused open leaves no empty pane");
    common::remove(&base);
}

#[tokio::test(flavor = "multi_thread")]
async fn spaces_roots_default_to_home_and_the_parents_of_recent_spaces() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let roots = |msg: ServerMsg| match msg {
        ServerMsg::DirRoots { roots, .. } => roots,
        other => panic!("expected dir_roots, got {other:?}"),
    };
    async fn get(ws: &mut Ws) -> String {
        let msg = ClientMsg::SettingsLs {
            req: Some(6),
            space: None,
        };
        match call(ws, msg).await {
            ServerMsg::Settings { settings, .. } => {
                settings
                    .into_iter()
                    .find(|s| s.key == "spaces.roots")
                    .unwrap()
                    .value
            }
            other => panic!("expected settings, got {other:?}"),
        }
    }
    let home = std::env::var("HOME").unwrap();
    assert_eq!(get(&mut ws).await, "~");
    assert_eq!(
        roots(call(&mut ws, ClientMsg::DirRoots { req: Some(7) }).await),
        std::slice::from_ref(&home)
    );

    let tmp = resolved("/tmp");
    for cwd in ["/usr/lib", tmp.as_str()] {
        let id = created(&mut ws, new_space(cwd)).await;
        ok(
            &mut ws,
            ClientMsg::SpaceClose {
                req: Some(8),
                id,
                if_empty: false,
            },
        )
        .await;
    }
    let tmp_parent = std::path::Path::new(&tmp).parent().unwrap().to_string_lossy().into_owned();
    assert_eq!(get(&mut ws).await, format!("~,{tmp_parent},/usr"));
    assert_eq!(
        roots(call(&mut ws, ClientMsg::DirRoots { req: Some(9) }).await),
        [home, tmp_parent, "/usr".to_string()]
    );
}

/// A project `wheel.toml` that links outside its space is read but never written: `config set`,
/// `artifact new`, `add` and `remove` are refused and the target's bytes stay. A link that stays
/// inside the directory is written through and remains a link, and the machine `wheel.toml`
/// writes through any link.
#[tokio::test(flavor = "multi_thread")]
async fn a_project_wheel_toml_linking_outside_its_space_is_never_written() {
    use std::os::unix::fs::symlink;
    let base = std::env::temp_dir().join(format!("wheel-link-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let page = base.join("page");
    std::fs::create_dir_all(&page).unwrap();
    std::fs::write(page.join("index.html"), "<p>page</p>").unwrap();

    // The outside target holds a setting and an artifact, so reads have something to find.
    let outside = base.join("outside.toml");
    let outside_text = format!(
        "[browser]\nhomepage = \"https://outside.example\"\n[artifacts.kept]\npath = \"{}\"\n",
        page.display()
    );
    std::fs::write(&outside, &outside_text).unwrap();
    let proj = base.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    symlink(&outside, proj.join("wheel.toml")).unwrap();
    let inst = base.join("inst");
    std::fs::create_dir_all(&inst).unwrap();
    let elsewhere = base.join("machine-target.toml");
    std::fs::write(&elsewhere, "").unwrap();
    symlink(&elsewhere, inst.join("wheel.toml")).unwrap();

    let (url, daemon) = start_daemon(Some(inst.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    let id = created(&mut ws, new_space(&proj.to_string_lossy())).await;
    let unchanged = || assert_eq!(std::fs::read_to_string(&outside).unwrap(), outside_text);
    let refused = |reply: ServerMsg| match reply {
        ServerMsg::Error { message, .. } => {
            assert!(message.contains("outside"), "{message}");
            assert!(
                message.contains("writes only inside the project"),
                "{message}"
            );
        }
        other => panic!("expected a refusal, got {other:?}"),
    };

    refused(
        call(
            &mut ws,
            ClientMsg::SettingSet {
                req: Some(40),
                key: "browser.homepage".into(),
                value: "https://two.example".into(),
                space: Some(id.clone()),
                machine: false,
            },
        )
        .await,
    );
    refused(
        call(
            &mut ws,
            ClientMsg::SettingUnset {
                req: Some(41),
                key: "browser.homepage".into(),
                space: Some(id.clone()),
                machine: false,
            },
        )
        .await,
    );
    refused(call(&mut ws, in_space(make("fresh", None), &id)).await);
    refused(
        call(
            &mut ws,
            ClientMsg::ArtifactAdd {
                req: Some(42),
                path: page.display().to_string(),
                name: Some("other".into()),
                scope: None,
                space: Some(id.clone()), pane: None,
                title: None,
                description: None,
                command: None,
                every: None,
            },
        )
        .await,
    );
    refused(
        call(
            &mut ws,
            ClientMsg::ArtifactRemove {
                req: Some(43),
                name: "kept".into(),
                scope: Some(ArtifactScope::Project),
                space: Some(id.clone()), pane: None,
            },
        )
        .await,
    );
    unchanged();
    assert!(std::fs::symlink_metadata(proj.join("wheel.toml"))
        .unwrap()
        .is_symlink());

    // Reads still follow the link.
    let (_, settings) = daemon.state().settings_ls(Some(&id)).unwrap();
    let homepage = settings
        .iter()
        .find(|s| s.key == "browser.homepage")
        .unwrap();
    assert_eq!(homepage.value, "https://outside.example");
    // The list marks the keys only this machine's file sets, so a client need not know them.
    assert!(!homepage.machine_only);
    let push_url = settings.iter().find(|s| s.key == "logs.push_url").unwrap();
    assert!(push_url.machine_only);
    let shown = artifact(&mut ws, show("kept", Some(ArtifactScope::Project))).await;
    assert_eq!(shown.name, "kept");

    // A link that stays inside the space is written through, and stays a link.
    let proj2 = base.join("proj2");
    std::fs::create_dir_all(proj2.join("config")).unwrap();
    std::fs::write(proj2.join("config/wheel.toml"), "").unwrap();
    symlink("config/wheel.toml", proj2.join("wheel.toml")).unwrap();
    let id2 = created(&mut ws, new_space(&proj2.to_string_lossy())).await;
    daemon
        .state()
        .setting_set("browser.homepage", "https://in.example", Some(&id2), false)
        .unwrap();
    assert!(std::fs::read_to_string(proj2.join("config/wheel.toml"))
        .unwrap()
        .contains("https://in.example"));
    assert!(std::fs::symlink_metadata(proj2.join("wheel.toml"))
        .unwrap()
        .is_symlink());

    // The machine file writes through a link that leaves the instance directory.
    artifact(
        &mut ws,
        ClientMsg::ArtifactAdd {
            req: Some(44),
            path: page.display().to_string(),
            name: Some("wide".into()),
            scope: Some(ArtifactScope::Machine),
            space: None, pane: None,
            title: None,
            description: None,
            command: None,
            every: None,
        },
    )
    .await;
    assert!(std::fs::read_to_string(&elsewhere)
        .unwrap()
        .contains("[artifacts.wide]"));
    common::remove(&base);
}

/// A post is a folder of data drawn by another artifact's page (ADR-0010): a pane on it serves the
/// renderer's page at its root and the post's own files under `data/`, `artifact new --renderer`
/// copies exactly the files it is given, and an entry that cannot work says why.
#[tokio::test(flavor = "multi_thread")]
async fn a_post_is_drawn_by_its_renderers_page_from_its_own_files() {
    let base = std::env::temp_dir().join(format!("wheel-post-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let proj = base.join("proj");
    let viewer = base.join("viewer");
    let loose = base.join("loose");
    for dir in [&proj, &viewer, &loose] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(viewer.join("index.html"), "<p>the viewer page</p>").unwrap();
    std::fs::write(loose.join("note.md"), "# note").unwrap();
    std::fs::write(loose.join("shot.png"), "png-bytes").unwrap();
    std::fs::write(loose.join("other.txt"), "not asked for").unwrap();
    register(&proj, "viewer", &viewer, "");
    // Entries written by hand that cannot work, each for its own reason.
    register(
        &proj,
        "refreshing",
        &loose,
        "renderer = \"viewer\"\ncommand = \"true\"\n",
    );
    register(&proj, "orphan", &loose, "renderer = \"nowhere\"\n");
    register(&proj, "uninstalled", &loose, "renderer = \"mockup\"\n");
    register(&proj, "chained", &loose, "renderer = \"refreshing\"\n");
    let inst = base.join("inst");
    std::fs::create_dir_all(&inst).unwrap();
    let (url, _) = start_daemon(Some(inst.join("spaces.json"))).await;
    let addr = url
        .trim_start_matches("ws://")
        .split('/')
        .next()
        .unwrap()
        .to_string();
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&proj.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    let shown = |name: &str| ClientMsg::ArtifactShow {
        req: Some(30),
        name: name.into(),
        scope: None,
        space: None, pane: None,
    };

    for (name, problem) in [
        ("refreshing", "a post carries no refresh command"),
        ("orphan", "renderer nowhere is not an artifact"),
        (
            "uninstalled",
            "renderer mockup is a built-in that is not installed: run `wheel artifact builtin install mockup`",
        ),
        ("chained", "renderer refreshing is a post"),
    ] {
        let info = artifact(&mut ws, shown(name)).await;
        assert!(
            info.problems.iter().any(|p| p == problem),
            "{name}: {:?}",
            info.problems
        );
    }

    // `artifact new --renderer` copies the files it is given and nothing else, with no page.
    let post = |from: &str, name: &str| wheel_proto::PostFile {
        name: name.into(),
        from: loose.join(from).display().to_string(),
    };
    let mut make = make("ask", None);
    if let ClientMsg::ArtifactNew {
        renderer, files, ..
    } = &mut make
    {
        *renderer = Some("viewer".into());
        *files = vec![
            post("note.md", "index.md"),
            post("shot.png", "img/shot.png"),
        ];
    }
    let made = artifact(&mut ws, make).await;
    assert_eq!(made.renderer.as_deref(), Some("viewer"));
    assert_eq!(made.page, None);
    assert!(made.problems.is_empty(), "{:?}", made.problems);
    let folder = std::path::PathBuf::from(&made.dir);
    assert_eq!(
        std::fs::read_to_string(folder.join("index.md")).unwrap(),
        "# note"
    );
    assert!(folder.join("img/shot.png").is_file());
    assert!(!folder.join("index.html").exists(), "no starter page");
    assert!(!folder.join("other.txt").exists());

    // A post whose renderer is missing is refused, and so is a renderer that is itself a post.
    for (renderer, why) in [("nowhere", "is not an artifact"), ("chained", "is a post")] {
        let bad = make_named("bad", renderer, vec![post("note.md", "index.md")]);
        let bad = aimed(&mut ws, bad).await;
        match call(&mut ws, bad).await {
            ServerMsg::Error { message, .. } => {
                assert!(message.contains(why), "{renderer}: {message}")
            }
            other => panic!("{renderer}: expected a refusal, got {other:?}"),
        }
    }
    assert!(!proj.join(".wheel/artifacts/bad").exists());

    // A pane on the post serves the renderer's page at its root and the post's files under data/.
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(31),
            pane: pane.clone(),
            kind: NewPaneKind::Web,
            artifact: Some("ask".into()),
            scope: None,
            url: None,
            plugin: None,
        },
    )
    .await;
    let cookie = format!("Cookie: wheel_token={TOKEN}\r\n");
    for (path, body) in [
        ("", "<p>the viewer page</p>"),
        ("data/index.md", "# note"),
        ("data/img/shot.png", "png-bytes"),
    ] {
        let (status, response) =
            http_get(&addr, &format!("/artifacts/{pane}/{path}"), &cookie).await;
        assert_eq!(status, 200, "{path}: {response}");
        assert!(response.ends_with(body), "{path}: {response}");
    }
    // The folder itself lists the files directly in it, so a renderer can find what it draws: no
    // subfolder, no dot-name, and no link leading out.
    std::fs::write(folder.join(".secret"), "hidden").unwrap();
    std::os::unix::fs::symlink(loose.join("other.txt"), folder.join("link.txt")).unwrap();
    for path in ["data/", "data"] {
        let (status, response) =
            http_get(&addr, &format!("/artifacts/{pane}/{path}"), &cookie).await;
        assert_eq!(status, 200, "{path}: {response}");
        assert!(response.ends_with("[\"index.md\"]"), "{path}: {response}");
    }
    let (status, _) = http_get(
        &addr,
        &format!("/artifacts/{pane}/data/../../etc/passwd"),
        &cookie,
    )
    .await;
    assert_eq!(status, 404, "a post's data/ stays inside the post");
    common::remove(&base);
}

/// An `artifact_new` request for a post of `files`, drawn by `renderer`.
fn make_named(name: &str, renderer: &str, files: Vec<wheel_proto::PostFile>) -> ClientMsg {
    let mut msg = make(name, None);
    if let ClientMsg::ArtifactNew {
        renderer: r,
        files: f,
        ..
    } = &mut msg
    {
        *r = Some(renderer.into());
        *f = files;
    }
    msg
}

/// A page's Send (`POST .wheel/submit`) stores the value under `submitted`, then delivers it to
/// what the entry names and nothing the page chooses: the entry's webhook gets the JSON, and a
/// `reply_to` pane that is no agent is reported as a failed delivery without losing the answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_pages_send_is_stored_and_delivered_where_the_entry_says() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir = std::env::temp_dir().join(format!("wheel-send-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let site = dir.join("site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.html"), "<p>form</p>").unwrap();
    // A webhook that records the one request it gets.
    let hook = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hook_url = format!("http://{}/answers", hook.local_addr().unwrap());
    let received = tokio::spawn(async move {
        let (mut stream, _) = hook.accept().await.unwrap();
        let mut seen = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stream.read(&mut buf).await.unwrap();
            seen.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&seen).to_string();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let want: usize = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse().unwrap())
                    })
                    .unwrap_or(0);
                if body.len() >= want {
                    stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                        .await
                        .unwrap();
                    return text;
                }
            }
        }
    });
    register(
        &dir,
        "form",
        std::path::Path::new("site"),
        &format!("reply_to = \"p1\"\nwebhook = \"{hook_url}\"\n"),
    );
    let inst = dir.join("inst");
    std::fs::create_dir_all(&inst).unwrap();
    let (url, _) = start_daemon(Some(inst.join("spaces.json"))).await;
    let addr = url
        .trim_start_matches("ws://")
        .split('/')
        .next()
        .unwrap()
        .to_string();
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&dir.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(40),
            pane: pane.clone(),
            kind: NewPaneKind::Web,
            artifact: Some("form".into()),
            scope: None,
            url: None,
            plugin: None,
        },
    )
    .await;
    let body = r#"{"answers":{"1":"B"},"note":"hi","summary":"1: 1B"}"#;
    let mut stream = TcpStream::connect(&addr).await.unwrap();
    let request = format!(
        "POST /artifacts/{pane}/.wheel/submit HTTP/1.1\r\nHost: {addr}\r\nCookie: wheel_token={TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let reply: serde_json::Value =
        serde_json::from_str(response.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(reply["state"], "ok");
    assert_eq!(reply["webhook"], "ok");
    assert!(
        reply["agent"].as_str().is_some_and(|m| m != "ok"),
        "{pane} is no agent, so that delivery fails: {reply}"
    );
    let posted = received.await.unwrap();
    assert!(posted.starts_with("POST /answers "), "{posted}");
    assert!(
        posted.contains(r#""summary":"1: 1B""#) && posted.contains(r#""post":"form""#),
        "{posted}"
    );
    // Whatever the deliveries did, the answer is stored for `artifact state submitted --wait`.
    match call(
        &mut ws,
        ClientMsg::ArtifactState {
            req: Some(41),
            pane: pane.clone(),
            key: Some("submitted".into()),
            wait_ms: None,
        },
    )
    .await
    {
        ServerMsg::PageState { values, .. } => {
            assert_eq!(values["submitted"]["answers"]["1"], "B");
            assert!(values["submitted"]["at"].as_u64().is_some());
        }
        other => panic!("expected the stored answer, got {other:?}"),
    }
    common::remove(&dir);
}

/// A page's verdict on a usage-review suggestion (`POST .wheel/review-flag`) lands in the usage
/// journal as `op=review.flag` with the suggestion id, verdict and note; a verdict that is neither
/// good nor bad is refused and journals nothing. Only the machine's `usage-review` page may flag:
/// a project artifact named `usage-review`, or a pane naming the machine's before its entry exists,
/// gets 403 and journals nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_pages_review_flag_is_journaled() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir = std::env::temp_dir().join(format!("wheel-flag-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let site = dir.join("site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.html"), "<p>review</p>").unwrap();
    register(&dir, "usage-review", std::path::Path::new("site"), "");
    let state_file = dir.join("inst").join("spaces.json");
    std::fs::create_dir_all(state_file.parent().unwrap()).unwrap();
    let (url, _) = start_daemon(Some(state_file.clone())).await;
    let addr = url
        .trim_start_matches("ws://")
        .split('/')
        .next()
        .unwrap()
        .to_string();
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&dir.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    let show = |scope: ArtifactScope| ClientMsg::PaneSetKind {
        files: None,
        home: None,
        req: Some(40),
        pane: pane.clone(),
        kind: NewPaneKind::Web,
        artifact: Some("usage-review".into()),
        scope: Some(scope),
        url: None,
        plugin: None,
    };
    ok(&mut ws, show(ArtifactScope::Project)).await;
    let post = |body: &'static str| {
        let (addr, pane) = (addr.clone(), pane.clone());
        async move {
            let mut stream = TcpStream::connect(&addr).await.unwrap();
            let request = format!(
                "POST /artifacts/{pane}/.wheel/review-flag HTTP/1.1\r\nHost: {addr}\r\nCookie: wheel_token={TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).await.unwrap();
            response
        }
    };
    let spoof = post(r#"{"id":"2026-10-28/1","verdict":"good"}"#).await;
    assert!(spoof.starts_with("HTTP/1.1 403"), "{spoof}");
    // Naming the machine scope is not enough: the machine's wheel.toml must hold the entry.
    ok(&mut ws, show(ArtifactScope::Machine)).await;
    let unlisted = post(r#"{"id":"2026-10-28/2","verdict":"good"}"#).await;
    assert!(unlisted.starts_with("HTTP/1.1 403"), "{unlisted}");
    register(&instance_dir(Some(&state_file)), "usage-review", &site, "");
    let bad = post(r#"{"id":"2026-10-28/3","verdict":"maybe"}"#).await;
    assert!(bad.starts_with("HTTP/1.1 400"), "{bad}");
    let taken = post(r#"{"id":"2026-10-28/3","verdict":"bad","note":"already do this"}"#).await;
    assert!(taken.starts_with("HTTP/1.1 204"), "{taken}");
    let journal = instance_dir(Some(&state_file)).join("usage.jsonl");
    let mut flags = Vec::new();
    for _ in common::until_hung() {
        let text = std::fs::read_to_string(&journal).unwrap_or_default();
        flags = text
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|l| l["op"] == "review.flag")
            .collect();
        if !flags.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(flags.len(), 1, "{flags:#?}");
    assert_eq!(flags[0]["id"], "2026-10-28/3");
    assert_eq!(flags[0]["verdict"], "bad");
    assert_eq!(flags[0]["note"], "already do this");
    assert_eq!(flags[0]["client"], "page");
    common::remove(&dir);
}

/// `chat.links.patterns` is a list in the file and JSON in the value; a project's list replaces
/// the machine's, a bad regular expression is a problem on the key and costs only its own entry,
/// and `pane_run` types a command into a new terminal pane beside the pane it names.
#[tokio::test(flavor = "multi_thread")]
async fn link_patterns_resolve_per_layer_skip_a_bad_entry_and_run_beside_a_pane() {
    let base = std::env::temp_dir().join(format!("wheel-patterns-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let (url, _) = start_daemon(Some(base.join("spaces.json"))).await;
    let machine_file = instance_dir(Some(&base.join("spaces.json"))).join("wheel.toml");
    std::fs::write(
        &machine_file,
        "[chat.links]\npatterns = [{ match = \"m-\\\\d+\", action = \"copy\" }]\n",
    )
    .unwrap();
    std::fs::write(
        project.join("wheel.toml"),
        "[chat.links]\npatterns = [\n { match = \"wheel-[a-z0-9.]+\", action = \"run\", command = \"echo shown-$((40+2))\" },\n { match = \"(\", action = \"copy\" },\n { match = \"#(\\\\d+)\", action = \"open\", url = \"https://github.com/McBrideMusings/wheel/issues/$1\" },\n]\n",
    )
    .unwrap();
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&project.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let space = spaces[0].id.clone();
    let pane = first_pane(&spaces[0].root);

    let all = settings_of(&mut ws, Some(&space)).await;
    let one = all.iter().find(|s| s.key == "chat.links.patterns").unwrap();
    let value: serde_json::Value = serde_json::from_str(&one.value).unwrap();
    assert_eq!(one.origin, SettingOrigin::Project);
    assert_eq!(value.as_array().unwrap().len(), 2, "{}", one.value);
    assert_eq!(value[0]["command"], "echo shown-$((40+2))");
    assert_eq!(
        value[1]["url"],
        "https://github.com/McBrideMusings/wheel/issues/$1"
    );
    let problem = one
        .problem
        .as_deref()
        .expect("the bad entry is a problem on the key");
    assert!(
        problem.contains("entry 2 is skipped") && problem.contains("\"(\""),
        "{problem}"
    );
    assert!(
        one.machine.as_deref().unwrap().contains("m-"),
        "the machine's list is still reported"
    );
    assert_eq!(one.default, r#"[{"match":"\\b[psw]\\d+\\b","action":"lookup"}]"#);

    // Written through the daemon, a list with a bad entry is refused whole and a good one is stored
    // as an array of tables.
    let e = set_setting(
        &mut ws,
        "chat.links.patterns",
        r#"[{"match":"(","action":"copy"}]"#,
        None,
        true,
    )
    .await
    .unwrap_err();
    assert!(e.contains("entry 1"), "{e}");
    let all = set_setting(
        &mut ws,
        "chat.links.patterns",
        r#"[{"match":"x+","action":"copy"}]"#,
        None,
        true,
    )
    .await
    .unwrap();
    assert!(all.iter().any(|s| s.key == "chat.links.patterns"
        && s.machine.as_deref().is_some_and(|m| m.contains("x+"))));
    assert!(std::fs::read_to_string(&machine_file)
        .unwrap()
        .contains("match = \"x+\""));

    // The first connection is attached to the first pane's output, so a second one asks.
    let mut ws = connect(&url).await;
    let beside = match call(
        &mut ws,
        ClientMsg::PaneRun {
            req: Some(90),
            pane: pane.clone(),
            command: "echo shown-$((40+2))".into(),
            focus: true,
            site: None,
            exec: false,
        },
    )
    .await
    {
        ServerMsg::Created { id, .. } => id,
        other => panic!("expected created, got {other:?}"),
    };
    let (spaces, _) = layout(&mut ws).await;
    let term = term_of(&spaces[0], &beside).expect("the run pane is a terminal");
    let text = term_text(&url, &term, "shown-42").await;
    assert!(text.contains("shown-42"), "{text:?}");
    let mut ws = connect(&url).await;
    let refused = call(
        &mut ws,
        ClientMsg::PaneRun {
            req: Some(91),
            pane,
            command: "  ".into(),
            focus: true,
            site: None,
            exec: false,
        },
    )
    .await;
    assert!(matches!(refused, ServerMsg::Error { .. }), "{refused:?}");
    common::remove(&base);
}

/// A focus request is a request to every client to show something, and changes nothing the
/// daemon holds: the layout it sends back is the one it had.
#[tokio::test(flavor = "multi_thread")]
async fn a_focus_request_tells_every_client_and_changes_no_state() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let mut watcher = connect(&url).await;
    let space = created(&mut ws, new_space("/tmp")).await;
    let (before, _) = layout(&mut ws).await;
    let pane = first_pane(&before[0].root);
    // The new space asked for itself to be shown; read past that request and the layout.
    while tokio::time::timeout(Duration::from_millis(100), watcher.next())
        .await
        .is_ok()
    {}
    while tokio::time::timeout(Duration::from_millis(100), ws.next())
        .await
        .is_ok()
    {}
    for (asked_space, asked_pane) in [(Some(space.clone()), None), (None, Some(pane.clone()))] {
        ws.send(Message::Text(
            serde_json::to_string(&ClientMsg::Focus {
                req: Some(7),
                space: asked_space,
                pane: asked_pane.clone(),
            })
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();
        // The asker's reply and the broadcast reach it in either order, so it reads both; the
        // watcher asked nothing and gets only the broadcast.
        for (who, asked) in [(&mut ws, true), (&mut watcher, false)] {
            let (mut shown_yet, mut replied) = (false, !asked);
            while !(shown_yet && replied) {
                match recv(who).await {
                    ServerMsg::SpaceFocused { space: shown, pane: shown_pane } => {
                        assert_eq!(shown, space);
                        assert_eq!(shown_pane, asked_pane);
                        shown_yet = true;
                    }
                    ServerMsg::Ok { req: 7 } if asked => replied = true,
                    ServerMsg::Spaces { .. } => {}
                    other => panic!("unexpected {other:?}"),
                }
            }
        }
    }
    let (after, _) = layout(&mut ws).await;
    assert_eq!(after, before, "a focus request changes no layout");
}

#[tokio::test]
async fn a_split_with_no_side_is_placed_by_panes_placement() {
    let proj = std::env::temp_dir().join(format!("wheel-placement-{}", std::process::id()));
    std::fs::create_dir_all(&proj).unwrap();
    let (url, _daemon) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let space = created(&mut ws, new_space(&proj.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let Node::Pane { id: first, .. } = spaces[0].root.clone() else {
        panic!("a new space holds one pane")
    };
    let split = |req, pane: &str| ClientMsg::PaneSplit {
        req: Some(req),
        pane: pane.into(),
        dir: None,
        focus: true,
        site: None,
    };
    let placed = |reply: ServerMsg| match reply {
        ServerMsg::Created {
            id,
            placed_by: Some(strategy),
            ..
        } => (id, strategy),
        other => panic!("expected created with placed_by, got {other:?}"),
    };
    let side_of = |spaces: &[SpaceInfo], new: &str| match &spaces[0].root {
        Node::Split { axis, b, .. } => {
            assert!(
                matches!(&**b, Node::Pane { id, .. } if id == new),
                "{new} is second"
            );
            *axis
        }
        other => panic!("expected a split, got {other:?}"),
    };

    // A pane with no known size splits right.
    let (second, by) = placed(call(&mut ws, split(10, &first)).await);
    assert_eq!(by, "dwindle");
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(side_of(&spaces, &second), Axis::Horizontal);

    // 200 columns by 20 rows is wider than tall: right. 80 by 40 is taller: below.
    ok(&mut ws, terminal(&second)).await;
    let (spaces, _) = layout(&mut ws).await;
    let term = term_of(&spaces[0], &second).expect("terminal pane");
    ok(
        &mut ws,
        ClientMsg::TermResize {
            req: Some(11),
            id: term.clone(),
            cols: 200,
            rows: 20,
        },
    )
    .await;
    let (third, _) = placed(call(&mut ws, split(12, &second)).await);
    let (spaces, _) = layout(&mut ws).await;
    let Node::Split { b, .. } = &spaces[0].root else {
        panic!("root splits")
    };
    let Node::Split {
        a, b: inner, axis, ..
    } = &**b
    else {
        panic!("the second pane was split")
    };
    assert_eq!(*axis, Axis::Horizontal, "200x20 splits right");
    assert!(matches!(&**a, Node::Pane { id, .. } if *id == second));
    assert!(matches!(&**inner, Node::Pane { id, .. } if *id == third));

    ok(
        &mut ws,
        ClientMsg::TermResize {
            req: Some(13),
            id: term,
            cols: 80,
            rows: 40,
        },
    )
    .await;
    let (fourth, _) = placed(call(&mut ws, split(14, &second)).await);
    let (spaces, _) = layout(&mut ws).await;
    let Node::Split { b, .. } = &spaces[0].root else {
        panic!("root splits")
    };
    let Node::Split { a: inner, .. } = &**b else {
        panic!("the second pane was split")
    };
    let Node::Split {
        axis, a, b: new, ..
    } = &**inner
    else {
        panic!("the second pane was split again")
    };
    assert_eq!(*axis, Axis::Vertical, "80x40 splits below");
    assert!(matches!(&**a, Node::Pane { id, .. } if *id == second));
    assert!(matches!(&**new, Node::Pane { id, .. } if *id == fourth));

    // `off` always goes right, and a named side ignores the setting.
    let set = call(
        &mut ws,
        ClientMsg::SettingSet {
            req: Some(15),
            key: "panes.placement".into(),
            value: "off".into(),
            space: Some(space.clone()),
            machine: false,
        },
    )
    .await;
    assert!(matches!(set, ServerMsg::Settings { .. }), "{set:?}");
    let (_, by) = placed(call(&mut ws, split(16, &second)).await);
    assert_eq!(by, "off");
    let named = call(
        &mut ws,
        ClientMsg::PaneSplit {
            req: Some(17),
            pane: second.clone(),
            dir: Some(Dir::Down),
            focus: true,
        site: None,
        },
    )
    .await;
    assert!(
        matches!(
            named,
            ServerMsg::Created {
                placed_by: None,
                ..
            }
        ),
        "{named:?}"
    );

    // Every strategy is accepted; anything else is refused naming the four.
    for (req, value) in [(18, "main-stack"), (19, "grid")] {
        let set = call(
            &mut ws,
            ClientMsg::SettingSet {
                req: Some(req),
                key: "panes.placement".into(),
                value: value.into(),
                space: Some(space.clone()),
                machine: false,
            },
        )
        .await;
        assert!(matches!(set, ServerMsg::Settings { .. }), "{set:?}");
    }
    match call(
        &mut ws,
        ClientMsg::SettingSet {
            req: Some(20),
            key: "panes.placement".into(),
            value: "spiral".into(),
            space: Some(space),
            machine: false,
        },
    )
    .await
    {
        ServerMsg::Error { message, .. } => {
            assert!(
                message.contains("dwindle, main-stack, grid, off"),
                "{message}"
            )
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// `pane_inspect`: eval, dom, a selector shot and the composite picture and movie go to a client that renders, and come back as the
/// page's text, its error message, or a PNG on disk; an empty pane, and a browser pane with no
/// client, are refused with their own messages.
#[tokio::test(flavor = "multi_thread")]
async fn a_browser_pane_is_inspected_through_a_rendering_client() {
    let base = std::env::temp_dir().join(format!("wheel-inspect-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let (url, _serving) = start_daemon(Some(base.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&project.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    let shot_path = base.join("h1.png");
    let inspect =
        |op: &str, arg: Option<&str>, path: Option<&std::path::Path>| ClientMsg::PaneInspect {
            req: Some(50),
            pane: pane.clone(),
            action: op.into(),
            arg: arg.map(str::to_string),
            path: path.map(|p| p.to_string_lossy().into_owned()),
            on: None,
        };
    let refusal = |reply: ServerMsg| match reply {
        ServerMsg::Error { message, .. } => message,
        other => panic!("expected a refusal, got {other:?}"),
    };

    assert!(
        refusal(call(&mut ws, inspect("eval", Some("1+1"), None)).await)
            .contains("is not a browser pane")
    );
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(30),
            pane: pane.clone(),
            kind: NewPaneKind::Browser,
            artifact: None,
            scope: None,
            url: Some("https://example.com/0".into()),
            plugin: None,
        },
    )
    .await;
    assert!(
        refusal(call(&mut ws, inspect("eval", Some("1+1"), None)).await)
            .contains("no client is connected")
    );

    // A client standing in for the Mac app: it answers each inspect request the way the page would.
    let mut renderer = connect(&url).await;
    renderer
        .send(Message::Text(
            serde_json::to_string(&ClientMsg::RenderOffer { kind: wheel_proto::ClientKind::Mac })
                .unwrap()
                .into(),
        ))
        .await
        .unwrap();
    // A request answered proves the offer was read before the first inspect.
    let _ = layout(&mut renderer).await;
    let answering = url.clone();
    tokio::spawn(async move {
        loop {
            let ServerMsg::InspectPane {
                id,
                action: op,
                arg,
                ..
            } = recv(&mut renderer).await
            else {
                continue;
            };
            // A picture or movie goes as bytes over HTTP; every other answer on the socket.
            let film = match (op.as_str(), arg.as_deref()) {
                ("record", Some("2")) => Some((Some((31, 2004)), b"movie".as_slice())),
                ("record-composite", Some("2")) => Some((Some((120, 2001)), b"layers".as_slice())),
                ("shot", Some("h1")) => Some((None, b"\x89PNG\r\n\x1a\nheading".as_slice())),
                ("composite", None) => Some((None, b"\x89PNG\r\n\x1a\nlayers".as_slice())),
                _ => None,
            };
            if let Some((film, bytes)) = film {
                let target = wheel_proto::render_target(id, film);
                assert_eq!(common::put(&answering, TOKEN, &target, bytes).await.0, 204);
                continue;
            }
            let answer = match (op.as_str(), arg.as_deref()) {
                ("eval", Some("1+1")) => ClientMsg::Inspected {
                    id,
                    text: "2".into(),
                },
                ("eval", _) => ClientMsg::RenderRefused {
                    id,
                    message: "x".into(),
                },
                ("eval_frame", Some(_)) => ClientMsg::Inspected {
                    id,
                    text: "7".into(),
                },
                ("dom", Some("h1")) => ClientMsg::Inspected {
                    id,
                    text: "<h1>Hi</h1>".into(),
                },
                (_, arg) => ClientMsg::RenderRefused {
                    id,
                    message: format!("no element matches {}", arg.unwrap_or("")),
                },
            };
            renderer
                .send(Message::Text(
                    serde_json::to_string(&answer).unwrap().into(),
                ))
                .await
                .unwrap();
        }
    });

    assert!(matches!(
        call(&mut ws, inspect("eval", Some("1+1"), None)).await,
        ServerMsg::Inspected { text, .. } if text == "2"
    ));
    assert_eq!(
        refusal(
            call(
                &mut ws,
                inspect("eval", Some("throw new Error(\"x\")"), None)
            )
            .await
        ),
        "x"
    );
    // A frame's script goes to the client whole; one that names no frame or no script does not go.
    assert!(matches!(
        call(&mut ws, inspect("eval_frame", Some(r#"{"frame":"https://game.test/","script":"score"}"#), None)).await,
        ServerMsg::Inspected { text, .. } if text == "7"
    ));
    for arg in [r#"{"script":"score"}"#, r#"{"frame":"","script":"score"}"#, "score"] {
        assert_eq!(
            refusal(call(&mut ws, inspect("eval_frame", Some(arg), None)).await),
            "eval_frame needs a frame address and a script"
        );
    }
    assert!(matches!(
        call(&mut ws, inspect("dom", Some("h1"), None)).await,
        ServerMsg::Inspected { text, .. } if text == "<h1>Hi</h1>"
    ));
    assert_eq!(
        refusal(call(&mut ws, inspect("dom", Some("h9"), None)).await),
        "no element matches h9"
    );
    assert!(matches!(
        call(&mut ws, inspect("shot", Some("h1"), Some(&shot_path))).await,
        ServerMsg::PaneShot { bytes: 15, .. }
    ));
    assert_eq!(
        std::fs::read(&shot_path).unwrap(),
        b"\x89PNG\r\n\x1a\nheading"
    );
    assert_eq!(
        refusal(call(&mut ws, inspect("shot", Some("h9"), Some(&shot_path))).await),
        "no element matches h9"
    );

    let mov_path = base.join("page.mp4");
    assert!(matches!(
        call(&mut ws, inspect("record", Some("2"), Some(&mov_path))).await,
        ServerMsg::PaneRecorded {
            bytes: 5,
            frames: 31,
            millis: 2004,
            ..
        }
    ));
    assert_eq!(std::fs::read(&mov_path).unwrap(), b"movie");
    assert!(
        refusal(call(&mut ws, inspect("record", Some("0"), Some(&mov_path))).await)
            .contains("1 to 60 seconds")
    );
    assert!(
        refusal(call(&mut ws, inspect("record", Some("2"), None)).await).contains("needs a path")
    );

    // `--composite`: the compositor's picture and movie reach the client under their own ops.
    let layers_path = base.join("layers.png");
    assert!(matches!(
        call(&mut ws, inspect("composite", None, Some(&layers_path))).await,
        ServerMsg::PaneShot { bytes: 14, .. }
    ));
    assert_eq!(std::fs::read(&layers_path).unwrap(), b"\x89PNG\r\n\x1a\nlayers");
    assert!(
        refusal(call(&mut ws, inspect("composite", None, None)).await).contains("needs a path")
    );
    let layers_mov = base.join("layers.mp4");
    assert!(matches!(
        call(&mut ws, inspect("record-composite", Some("2"), Some(&layers_mov))).await,
        ServerMsg::PaneRecorded {
            bytes: 6,
            frames: 120,
            millis: 2001,
            ..
        }
    ));
    assert_eq!(std::fs::read(&layers_mov).unwrap(), b"layers");
}

/// `pane_inspect` on a plugin pane: `observe`, `click`, `type`, `set` and `scroll` go to a client that
/// draws the pane and come back as its text or its refusal; the browser's ops and `key` are refused
/// naming the pane as a plugin pane.
#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_pane_is_observed_and_driven_through_a_rendering_client() {
    let base = std::env::temp_dir().join(format!("wheel-plugin-inspect-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let package = base.join("proj/.wheel/plugins/demo");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("wheel-plugin.toml"), plugin_manifest("demo")).unwrap();
    std::fs::write(package.join("main.luau"), "-- one").unwrap();
    // A wheel.toml makes the folder its own project, whatever sits above the temporary directory.
    std::fs::write(base.join("proj/wheel.toml"), "").unwrap();
    let project = base.join("proj").canonicalize().unwrap();
    let (url, _serving) = start_daemon(Some(base.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&project.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    let inspect = |op: &str, arg: Option<&str>| ClientMsg::PaneInspect {
        req: Some(50),
        pane: pane.clone(),
        action: op.into(),
        arg: arg.map(str::to_string),
        path: None,
        on: None,
    };
    let refusal = |reply: ServerMsg| match reply {
        ServerMsg::Error { message, .. } => message,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert!(refusal(call(&mut ws, inspect("observe", None)).await).contains("is not a browser pane"));
    ok(&mut ws, set_plugin(&pane, Some(("demo", "main")))).await;
    assert!(refusal(call(&mut ws, inspect("observe", None)).await).contains("no client is connected"));

    // A client standing in for the Mac app: it answers observe with a control list and refuses a click on a missing control.
    let mut renderer = connect(&url).await;
    renderer
        .send(Message::Text(
            serde_json::to_string(&ClientMsg::RenderOffer { kind: wheel_proto::ClientKind::Mac }).unwrap().into(),
        ))
        .await
        .unwrap();
    let _ = layout(&mut renderer).await;
    tokio::spawn(async move {
        loop {
            let ServerMsg::InspectPane { id, action, arg, .. } = recv(&mut renderer).await else { continue };
            let answer = match (action.as_str(), arg.as_deref()) {
                ("observe", _) => ClientMsg::Inspected { id, text: r#"{"elements":[{"id":"root/Button0","role":"Button","label":"Frames"}]}"#.into() },
                ("click", Some(arg)) if arg.contains("root/Button0") => ClientMsg::Inspected { id, text: r#"{"element":"root/Button0","action":"press"}"#.into() },
                _ => ClientMsg::RenderRefused { id, message: "unknown_element: no such control".into() },
            };
            renderer.send(Message::Text(serde_json::to_string(&answer).unwrap().into())).await.unwrap();
        }
    });

    assert!(matches!(
        call(&mut ws, inspect("observe", None)).await,
        ServerMsg::Inspected { text, .. } if text.contains("\"label\":\"Frames\"")
    ));
    assert!(matches!(
        call(&mut ws, inspect("click", Some(r#"{"id":"root/Button0"}"#))).await,
        ServerMsg::Inspected { text, .. } if text.contains("press")
    ));
    assert_eq!(
        refusal(call(&mut ws, inspect("click", Some(r#"{"id":"root/Nope0"}"#))).await),
        "unknown_element: no such control"
    );
    for op in ["key", "eval", "dom"] {
        let message = refusal(call(&mut ws, inspect(op, Some("x"))).await);
        assert!(message.contains("is a plugin pane") && message.contains(op), "{op}: {message}");
    }
}

fn work_of(node: &Node, pane: &str) -> Option<wheel_proto::PaneWork> {
    match node {
        Node::Pane { id, work, .. } => (id == pane).then(|| work.clone().map(|w| *w)).flatten(),
        Node::Split { a, b, .. } => work_of(a, pane).or_else(|| work_of(b, pane)),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn declared_work_shows_in_the_layout_survives_a_restart_and_goes_with_the_pane() {
    use wheel_proto::{WorkItem, WorkKind, WorkStage};
    let dir = std::env::temp_dir().join(format!("wheel-work-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let state_file = dir.join("spaces.json");

    let (url, first_daemon) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let left = first_pane(&spaces[0].root);
    let right = created(
        &mut ws,
        ClientMsg::PaneSplit {
            req: Some(3),
            pane: left.clone(),
            dir: Some(Dir::Right),
            focus: true,
        site: None,
        },
    )
    .await;
    let declare =
        |pane: &str, id: &str, stage: Option<WorkStage>, note: Option<&str>| ClientMsg::WorkSet {
            req: Some(9),
            pane: pane.to_string(),
            items: vec![WorkItem {
                kind: WorkKind::Bead,
                id: id.to_string(),
            }],
            stage,
            note: note.map(str::to_string),
        };
    ok(
        &mut ws,
        declare(
            &left,
            "wheel-98u",
            Some(WorkStage::Build),
            Some("cargo test"),
        ),
    )
    .await;
    ok(&mut ws, declare(&right, "wheel-9gxt.8", None, None)).await;
    let (spaces, _) = layout(&mut ws).await;
    let want_left = wheel_proto::PaneWork {
        items: vec![WorkItem {
            kind: WorkKind::Bead,
            id: "wheel-98u".into(),
        }],
        stage: Some(WorkStage::Build),
        note: Some("cargo test".into()),
    };
    assert_eq!(work_of(&spaces[0].root, &left), Some(want_left.clone()));
    assert_eq!(
        work_of(&spaces[0].root, &right).map(|w| w.items[0].id.clone()),
        Some("wheel-9gxt.8".to_string()),
        "two panes hold different declarations"
    );
    let refused = call(&mut ws, declare("p999", "x", None, None)).await;
    assert!(
        matches!(refused, ServerMsg::Error { ref message, .. } if message == "no pane p999"),
        "{refused:?}"
    );
    drop(ws);
    first_daemon.abort();

    let (url, _) = start_daemon(Some(state_file)).await;
    let mut ws = connect(&url).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(
        work_of(&spaces[0].root, &left),
        Some(want_left),
        "a restart keeps the declaration"
    );

    ok(&mut ws, terminal(&right)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(
        work_of(&spaces[0].root, &right),
        None,
        "changing the pane's kind clears it"
    );
    ok(
        &mut ws,
        ClientMsg::WorkSet {
            req: Some(10),
            pane: left.clone(),
            items: Vec::new(),
            stage: None,
            note: None,
        },
    )
    .await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(work_of(&spaces[0].root, &left), None, "an empty set clears");
    ok(&mut ws, declare(&left, "wheel-98u", None, None)).await;
    ok(
        &mut ws,
        ClientMsg::PaneClose {
            req: Some(11),
            pane: left.clone(),
            force: false,
        },
    )
    .await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(
        work_of(&spaces[0].root, &left),
        None,
        "a closed pane holds none"
    );
    common::remove(&dir);
}

fn make_url(name: &str, url: &str, expires_in: Option<u64>) -> ClientMsg {
    let mut msg = make(name, None);
    if let ClientMsg::ArtifactNew {
        url: u,
        expires_in: e,
        ..
    } = &mut msg
    {
        *u = Some(url.into());
        *e = expires_in;
    }
    msg
}

/// An entry that names a `url` instead of a folder lists with that url and no page, writes no
/// folder, and showing it in a pane makes the pane a browser pane at the url, with no watch or
/// data directory (ADR-0018).
#[tokio::test(flavor = "multi_thread")]
async fn a_url_artifact_opens_a_browser_pane() {
    let base = std::env::temp_dir().join(format!("wheel-url-artifact-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let project = base.canonicalize().unwrap().join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let (url, _) = start_daemon(Some(base.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&project.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);

    let made = artifact(&mut ws, make_url("sim", "http://127.0.0.1:3100/", None)).await;
    assert_eq!(
        made.url.as_deref(),
        Some("http://127.0.0.1:3100/"),
        "{made:?}"
    );
    assert_eq!(
        (made.page.as_deref(), made.dir.as_str()),
        (None, ""),
        "{made:?}"
    );
    assert!(made.problems.is_empty(), "{made:?}");
    assert!(
        !project.join(".wheel").exists(),
        "no folder is made for a url"
    );
    let written = std::fs::read_to_string(project.join("wheel.toml")).unwrap();
    assert!(
        written.contains("url = \"http://127.0.0.1:3100/\""),
        "{written}"
    );
    assert!(!written.contains("path"), "{written}");

    // A page the browser pane may not open is refused before anything is written.
    let bad = call(&mut ws, make_url("bad", "ftp://host/", None)).await;
    assert!(matches!(bad, ServerMsg::Error { .. }), "{bad:?}");
    // A folder-only option beside it is refused too.
    let both = call(
        &mut ws,
        make_url("both", "http://127.0.0.1:3100/", Some(60)),
    )
    .await;
    assert!(matches!(both, ServerMsg::Error { .. }), "{both:?}");

    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(30),
            pane: pane.clone(),
            kind: NewPaneKind::Web,
            artifact: Some("sim".into()),
            scope: None,
            url: None,
            plugin: None,
        },
    )
    .await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(
        find_kind(&spaces[0].root, &pane),
        Some(&PaneKind::Browser {
            url: "http://127.0.0.1:3100/".into(),
            extra: Default::default()
        })
    );
    assert!(watches(&mut ws).await.is_empty(), "no watch for a url");
}

/// Promoting an ad hoc artifact asks a person first: a denial leaves the entry and its expiry as
/// they were, an allowance rewrites it in the target scope with no expiry, and the folder stays
/// where it was.
#[tokio::test(flavor = "multi_thread")]
async fn promoting_an_ad_hoc_artifact_waits_for_a_person() {
    let base = std::env::temp_dir().join(format!("wheel-promote-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let proj = base.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    let (url, _) = start_daemon(Some(base.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&proj.to_string_lossy())).await;

    let adhoc = ClientMsg::ArtifactNew {
        renderer: None,
        files: vec![],
        reply_to: None,
        webhook: None,
        description: None,
        url: None,
        ends_with_pane: None,
        expires_in: Some(3600),
        req: Some(40),
        name: "scratch".into(),
        scope: Some(ArtifactScope::Project),
        space: None, pane: None,
        path: None,
        by: None,
    };
    let made = artifact(&mut ws, adhoc).await;
    assert!(made.expires_at.is_some(), "{made:?}");

    let promote = |req: u64| ClientMsg::ArtifactPromote {
        req: Some(req),
        name: "scratch".into(),
        to: ArtifactScope::Machine,
        scope: None,
        space: None, pane: None,
        from: None,
    };
    // Sends the request, answers the permission prompt it raises, and returns the reply.
    async fn answered(ws: &mut Ws, msg: ClientMsg, choice: &str) -> ServerMsg {
        let msg = aimed(ws, msg).await;
        ws.send(Message::Text(serde_json::to_string(&msg).unwrap().into()))
            .await
            .unwrap();
        let id = loop {
            if let ServerMsg::PermRequested { perm } = recv(ws).await {
                break perm.id;
            }
        };
        let answer = ClientMsg::PermAnswer {
            req: None,
            id,
            choice: choice.into(),
        };
        ws.send(Message::Text(serde_json::to_string(&answer).unwrap().into()))
            .await
            .unwrap();
        loop {
            let reply = recv(ws).await;
            if matches!(reply, ServerMsg::Artifact { .. } | ServerMsg::Error { .. }) {
                return reply;
            }
        }
    }

    let denied = answered(&mut ws, promote(41), "deny").await;
    assert!(matches!(denied, ServerMsg::Error { .. }), "{denied:?}");
    let still = artifact(&mut ws, show("scratch", None)).await;
    assert_eq!(
        (still.scope, still.expires_at),
        (ArtifactScope::Project, made.expires_at),
        "{still:?}"
    );

    let ServerMsg::Artifact { artifact: kept, .. } = answered(&mut ws, promote(42), "allow").await
    else {
        panic!("promotion was refused");
    };
    assert_eq!(
        (kept.scope, kept.expires_at, kept.problems.as_slice()),
        (ArtifactScope::Machine, None, &[][..]),
        "{kept:?}"
    );
    let machine = std::fs::read_to_string(base.join("wheel.toml")).unwrap();
    assert!(machine.contains("[artifacts.scratch]"), "{machine}");
    assert!(!machine.contains("pane"), "promote writes no pane key:\n{machine}");
    assert_eq!(kept.dir, made.dir);
    assert!(std::path::Path::new(&kept.dir).is_dir());
    let listed = artifact(&mut ws, show("scratch", None)).await;
    assert_eq!(listed.scope, ArtifactScope::Machine);
    common::remove(&base);
}

/// A new space, split, open and run each ask clients to show nothing unless given `focus`, and
/// with it ask every client (`space_focused`) to show the new space or pane. The daemon holds no
/// view either way.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_pane_or_space_is_shown_only_when_asked() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let mut watcher = connect(&url).await;
    let dir = std::env::temp_dir().canonicalize().unwrap();
    let dir = dir.to_str().unwrap();

    /// The `space_focused` requests the watcher has received so far.
    /// Waits for `due` of them, then for 300 ms of quiet, for any that should not have come.
    async fn shown(watcher: &mut Ws, due: usize) -> Vec<(String, Option<String>)> {
        let mut found = Vec::new();
        loop {
            let wait = if found.len() < due { common::HANG } else { Duration::from_millis(300) };
            let Ok(Some(Ok(Message::Text(text)))) = tokio::time::timeout(wait, watcher.next()).await else {
                break;
            };
            if let ServerMsg::SpaceFocused { space, pane } = serde_json::from_str(&text).unwrap() {
                found.push((space, pane));
            }
        }
        found
    }

    let space_msg = |req, focus| ClientMsg::SpaceCreate {
        req: Some(req),
        cwd: Some(dir.into()),
        name: None,
        focus,
        pane: None,
        session: None,
    };
    let a = created(&mut ws, space_msg(9, false)).await;
    assert!(shown(&mut watcher, 0).await.is_empty(), "a new space is not shown unasked");
    let b = created(&mut ws, space_msg(10, false)).await;
    let (spaces, _) = layout(&mut ws).await;
    let b_first = first_pane(&spaces.iter().find(|s| s.id == b).unwrap().root);

    let split = |req, pane: &str, focus| ClientMsg::PaneSplit {
        req: Some(req),
        pane: pane.into(),
        dir: Some(Dir::Right),
        focus,
        site: None,
    };
    created(&mut ws, split(12, &b_first, false)).await;
    created(
        &mut ws,
        ClientMsg::PaneOpen { reuse: false, files: None,
            home: None,
            req: Some(13),
            pane: b_first.clone(),
            dir: Some(Dir::Down),
            url: Some("https://example.com/".into()),
            artifact: None,
            scope: None,
            focus: false,
            site: None,
        },
    )
    .await;
    created(
        &mut ws,
        ClientMsg::PaneRun {
            req: Some(14),
            pane: b_first.clone(),
            command: "true".into(),
            focus: false,
            site: None,
            exec: false,
        },
    )
    .await;
    assert!(shown(&mut watcher, 0).await.is_empty(), "a split, an open and a run show nothing unasked");

    let focused = created(&mut ws, split(15, &b_first, true)).await;
    assert_eq!(shown(&mut watcher, 1).await, vec![(b.clone(), Some(focused))]);

    let c = created(&mut ws, space_msg(16, true)).await;
    assert_eq!(shown(&mut watcher, 1).await, vec![(c, None)]);
    let _ = a;
}

/// Each client reports what its windows show; the daemon lists every client's report, never
/// sends one client's view to another, and forgets a client's windows when it disconnects
/// (ADR-0021).
#[tokio::test(flavor = "multi_thread")]
async fn clients_report_views_that_do_not_reach_each_other() {
    let (url, _) = start_daemon(None).await;
    let mut mac = connect(&url).await;
    let mut phone = connect(&url).await;
    let mut cli = connect(&url).await;
    let a = created(&mut mac, new_space("/tmp")).await;
    let b = created(&mut mac, new_space("/")).await;
    let (spaces, _) = layout(&mut mac).await;
    let pane_a = first_pane(&spaces.iter().find(|s| s.id == a).unwrap().root);
    let pane_b = first_pane(&spaces.iter().find(|s| s.id == b).unwrap().root);
    let view = |window: &str, space: &str, pane: &str| ClientMsg::View {
        req: Some(40),
        window: window.into(),
        session: None,
        space: Some(space.into()),
        pane: Some(pane.into()),
    };
    ok(&mut mac, view("w1", &a, &pane_a)).await;
    ok(&mut phone, view("phone", &b, &pane_b)).await;
    let ServerMsg::Clients { clients, .. } =
        call(&mut cli, ClientMsg::ClientLs { req: Some(41) }).await
    else {
        panic!("clients")
    };
    assert_eq!(clients.len(), 2, "{clients:?}");
    let windows: Vec<_> = clients
        .iter()
        .flat_map(|c| c.windows.iter())
        .map(|w| (w.window.clone(), w.space.clone().unwrap()))
        .collect();
    assert!(windows.contains(&("w1".to_string(), a.clone())), "{windows:?}");
    assert!(windows.contains(&("phone".to_string(), b.clone())), "{windows:?}");

    // The phone switches space; the Mac's view is what it was, and nothing was sent to the Mac.
    ok(&mut phone, view("phone", &a, &pane_a)).await;
    let ServerMsg::Clients { clients, .. } =
        call(&mut cli, ClientMsg::ClientLs { req: Some(42) }).await
    else {
        panic!("clients")
    };
    let mac_view: Vec<_> = clients
        .iter()
        .flat_map(|c| c.windows.iter())
        .filter(|w| w.window == "w1")
        .collect();
    assert_eq!(mac_view.len(), 1);
    assert_eq!(mac_view[0].space.as_deref(), Some(a.as_str()));
    let phone_view: Vec<_> = clients
        .iter()
        .flat_map(|c| c.windows.iter())
        .filter(|w| w.window == "phone")
        .collect();
    assert_eq!(phone_view[0].space.as_deref(), Some(a.as_str()));
    while let Ok(Some(Ok(Message::Text(text)))) =
        tokio::time::timeout(Duration::from_millis(100), mac.next()).await
    {
        let msg: ServerMsg = serde_json::from_str(&text).unwrap();
        assert!(
            !matches!(msg, ServerMsg::SpaceFocused { .. } | ServerMsg::Clients { .. }),
            "the phone's view reached the Mac: {msg:?}"
        );
    }

    // A view of a space or pane that is gone is listed without it.
    ok(&mut phone, view("phone", "s999", &pane_a)).await;
    let ServerMsg::Clients { clients, .. } =
        call(&mut cli, ClientMsg::ClientLs { req: Some(44) }).await
    else {
        panic!("clients")
    };
    let phone_view: Vec<_> = clients
        .iter()
        .flat_map(|c| c.windows.iter())
        .filter(|w| w.window == "phone")
        .collect();
    assert_eq!(phone_view[0].space, None);
    assert_eq!(phone_view[0].pane.as_deref(), Some(pane_a.as_str()));

    drop(phone);
    let mut clients = Vec::new();
    for _ in common::until_hung() {
        let ServerMsg::Clients { clients: listed, .. } =
            call(&mut cli, ClientMsg::ClientLs { req: Some(43) }).await
        else {
            panic!("clients")
        };
        clients = listed;
        if clients.len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(clients.len(), 1, "a closed connection's windows are gone: {clients:?}");
}

/// The daemon has no active space: an artifact verb that names none fails naming `--space`.
#[tokio::test(flavor = "multi_thread")]
async fn an_artifact_verb_with_no_space_is_refused_naming_space() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let reply = call(
        &mut ws,
        ClientMsg::ArtifactNew {
            renderer: None,
            files: vec![],
            reply_to: None,
            webhook: None,
            description: None,
            url: None,
            req: Some(70),
            name: "scratch".into(),
            scope: Some(wheel_proto::ArtifactScope::Project),
            space: None, pane: None,
            path: None,
            ends_with_pane: None,
            expires_in: None,
            by: None,
        },
    )
    .await;
    assert!(
        matches!(&reply, ServerMsg::Error { message, .. } if message.contains("--space")),
        "{reply:?}"
    );
}

/// A hand edit of a `usage.*` setting sends the usage board again, so the strip redraws.
#[tokio::test(flavor = "multi_thread")]
async fn a_hand_edit_of_a_usage_setting_sends_the_board() {
    let base = std::env::temp_dir().join(format!("wheel-usage-edit-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let (url, daemon) = start_daemon(Some(base.join("spaces.json"))).await;
    let machine_file = instance_dir(Some(&base.join("spaces.json"))).join("wheel.toml");
    let mut ws = connect(&url).await;
    // An edit made before the watch has its baseline is part of it, and says nothing.
    for _ in common::until_hung() {
        if daemon.state().settings_baselined() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    std::fs::write(&machine_file, "[usage]\nmeters = \"claude:weekly:meter\"\n").unwrap();
    loop {
        if let ServerMsg::UsageChanged { board } = recv(&mut ws).await {
            if board.meters.len() == 1 {
                break;
            }
        }
    }
}

/// A hand edit of this machine's `wheel.toml` or a space's reaches a connected client as the same
/// `Settings` message a `setting_set` sends; a file that stops parsing keeps the last good value
/// and carries the error as the setting's problem; a write wheeld made itself is not sent twice.
#[tokio::test(flavor = "multi_thread")]
async fn a_hand_edit_of_wheel_toml_reaches_a_connected_client() {
    let base = std::env::temp_dir().join(format!("wheel-toml-edit-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.canonicalize().unwrap();
    let (url, daemon) = start_daemon(Some(base.join("spaces.json"))).await;
    let machine_file = instance_dir(Some(&base.join("spaces.json"))).join("wheel.toml");
    let mut ws = connect(&url).await;
    let mut other = connect(&url).await;
    created(&mut ws, new_space(&project.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let space = spaces[0].id.clone();
    // An edit made before the watch has its baseline is part of it, and says nothing.
    for _ in common::until_hung() {
        if daemon.state().settings_baselined() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let size = |list: &[wheel_proto::SettingInfo]| {
        let one = list.iter().find(|s| s.key == "chat.font.size").unwrap();
        (one.value.clone(), one.origin, one.problem.clone())
    };

    std::fs::write(&machine_file, "[chat.font]\nsize = 18\n").unwrap();
    // Drain broadcasts until the machine view shows the new size.
    let machine_view = loop {
        let (told_for, list) = settings_broadcast(&mut other).await;
        if told_for.is_none() {
            break list;
        }
    };
    assert_eq!(
        size(&machine_view),
        ("18".into(), SettingOrigin::Machine, None)
    );
    let (_, list) = loop {
        let (told_for, list) = settings_broadcast(&mut other).await;
        if told_for.as_deref() == Some(space.as_str()) {
            break (told_for, list);
        }
    };
    assert_eq!(size(&list), ("18".into(), SettingOrigin::Machine, None));

    // A project edit wins for its space.
    std::fs::write(project.join("wheel.toml"), "[chat.font]\nsize = 20\n").unwrap();
    let list = loop {
        let (told_for, list) = settings_broadcast(&mut other).await;
        if told_for.as_deref() == Some(space.as_str()) {
            break list;
        }
    };
    assert_eq!(size(&list), ("20".into(), SettingOrigin::Project, None));

    // A file that does not parse keeps the last good value, with the reason beside it.
    std::fs::write(&machine_file, "[chat.font\nsize = ").unwrap();
    let list = loop {
        let (told_for, list) = settings_broadcast(&mut other).await;
        if told_for.is_none() {
            break list;
        }
    };
    let (value, _, problem) = size(&list);
    assert_eq!(value, "18");
    assert!(problem.unwrap().contains("not valid TOML"));

    // Fixed again, the problem goes.
    std::fs::write(&machine_file, "[chat.font]\nsize = 16\n").unwrap();
    let list = loop {
        let (told_for, list) = settings_broadcast(&mut other).await;
        if told_for.is_none() {
            break list;
        }
    };
    assert_eq!(size(&list), ("16".into(), SettingOrigin::Machine, None));

    // A write wheeld makes itself is told once, by the write, and not again by the watch.
    set_setting(&mut ws, "chat.font.size", "12", None, true)
        .await
        .unwrap();
    let list = loop {
        let (told_for, list) = settings_broadcast(&mut other).await;
        if told_for.is_none() {
            break list;
        }
    };
    assert_eq!(size(&list).0, "12");
    // Anything already queued came from the edits above; what arrives after is the repeat.
    while tokio::time::timeout(Duration::from_millis(1500), settings_broadcast(&mut other))
        .await
        .is_ok()
    {}
    set_setting(&mut ws, "chat.font.size", "13", None, true)
        .await
        .unwrap();
    let (_, told) = settings_broadcast(&mut other).await;
    assert_eq!(size(&told).0, "13");
    let again = tokio::time::timeout(
        Duration::from_millis(1500),
        settings_broadcast(&mut other),
    )
    .await;
    assert!(
        again.is_err(),
        "the watch repeated wheeld's own write: {again:?}"
    );
}

fn split_msg(req: u64, pane: &str, dir: Option<Dir>, site: Option<wheel_proto::PaneSite>) -> ClientMsg {
    ClientMsg::PaneSplit {
        req: Some(req),
        pane: pane.into(),
        dir,
        focus: false,
        site,
    }
}

fn set_site(req: u64, pane: &str, site: wheel_proto::PaneSite) -> ClientMsg {
    ClientMsg::PaneSetSite {
        req: Some(req),
        pane: pane.into(),
        site,
    }
}

fn pane_ids(node: &Node) -> Vec<String> {
    wheeld::spaces::panes(node)
        .into_iter()
        .map(|(id, _)| id.to_string())
        .collect()
}

/// A popped pane's floating window has a frame wheeld keeps (wheel-eg4e.19.2): set by
/// `pane_set_frame`, shared by its popped tree, kept through a visit to the grid, and refused for
/// a pane that is not popped out.
#[tokio::test(flavor = "multi_thread")]
async fn a_popped_pane_keeps_the_frame_it_was_placed_at() {
    use wheel_proto::{PaneFrame, PaneSite::{Grid, Popped}};
    let (url, _daemon) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let a = first_pane(&spaces[0].root);
    let b = created(&mut ws, split_msg(2, &a, Some(Dir::Right), None)).await;
    ok(&mut ws, set_site(3, &b, Popped)).await;
    let place = |req, pane: &str, frame| ClientMsg::PaneSetFrame { req: Some(req), pane: pane.into(), frame };
    let frame = PaneFrame { x: 40., y: 40., w: 600., h: 400. };

    // Case 1: the frame placed is the frame listed.
    ok(&mut ws, place(4, &b, frame)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces[0].frames.get(&b), Some(&frame));

    // A pane split into the popped tree is placed with its tree.
    let c = created(&mut ws, split_msg(5, &b, Some(Dir::Down), None)).await;
    let moved = PaneFrame { x: 10., y: 20., w: 500., h: 300. };
    ok(&mut ws, place(6, &c, moved)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces[0].frames.get(&b), Some(&moved));
    assert_eq!(spaces[0].frames.get(&c), Some(&moved));

    // Case 4: into the grid and out again, the pane keeps its frame.
    ok(&mut ws, set_site(7, &b, Grid)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces[0].site_of(&b), Some(Grid));
    ok(&mut ws, set_site(8, &b, Popped)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces[0].site_of(&b), Some(Popped));
    assert_eq!(spaces[0].frames.get(&b), Some(&moved));

    // Case 5: a pane in the grid is refused, and the message names it.
    let grid = first_pane(&spaces[0].root);
    let refused = call(&mut ws, place(9, &grid, frame)).await;
    let ServerMsg::Error { message, .. } = refused else { panic!("expected an error, got {refused:?}") };
    assert!(message.contains(&grid) && message.contains("not popped out"), "{message}");

    // A closed pane takes its frame with it.
    ok(&mut ws, ClientMsg::PaneClose { req: Some(10), pane: c.clone(), force: false }).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces[0].frames.get(&c), None);
    assert_eq!(spaces[0].frames.get(&b), Some(&moved));

    // A frame no window can have is refused over the socket too.
    let bad = PaneFrame { x: 0., y: 0., w: -5., h: 0. };
    assert!(matches!(call(&mut ws, place(11, &b, bad)).await, ServerMsg::Error { .. }));

    // Two popped trees merged by a move share one frame, the first pane's.
    let d = created(&mut ws, split_msg(12, &grid, None, Some(Popped))).await;
    let other = PaneFrame { x: 300., y: 200., w: 400., h: 300. };
    ok(&mut ws, place(13, &d, other)).await;
    let beside = wheel_proto::MoveTarget::Beside { pane: b.clone(), dir: Dir::Left };
    ok(&mut ws, ClientMsg::PaneMove { req: Some(14), pane: d.clone(), to: beside }).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces[0].popped.len(), 1);
    assert_eq!(spaces[0].frames.get(&b), Some(&other));
    assert_eq!(spaces[0].frames.get(&d), Some(&other));

    // A pane moved to another space takes its frame there.
    let to = wheel_proto::MoveTarget::NewSpace { name: None, focus: false };
    ok(&mut ws, ClientMsg::PaneMove { req: Some(15), pane: d.clone(), to }).await;
    let (spaces, _) = layout(&mut ws).await;
    let there = spaces.iter().find(|s| s.site_of(&d).is_some()).expect("d is in a space");
    assert_eq!(there.frames.get(&d), Some(&other));
    assert_eq!(spaces[0].frames.get(&d), None);
}

/// A pane is in the grid, popped out or in the tray; wheeld holds which, and the moves keep every
/// pane's id.
#[tokio::test(flavor = "multi_thread")]
async fn a_pane_moves_between_the_grid_popped_trees_and_the_tray() {
    use wheel_proto::PaneSite::{Backgrounded, Grid, Popped};
    let (url, _daemon) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let a = first_pane(&spaces[0].root);
    let b = created(&mut ws, split_msg(2, &a, Some(Dir::Right), None)).await;
    let c = created(&mut ws, split_msg(3, &b, Some(Dir::Right), None)).await;

    // Case 1: popping a grid pane out takes it from the grid and makes it a tree of its own.
    ok(&mut ws, set_site(4, &b, Popped)).await;
    let (spaces, _) = layout(&mut ws).await;
    let space = &spaces[0];
    assert_eq!(pane_ids(&space.root), vec![a.clone(), c.clone()]);
    assert_eq!(space.popped.len(), 1);
    assert!(matches!(&space.popped[0], Node::Pane { id, .. } if *id == b));
    assert_eq!(space.site_of(&b), Some(Popped));

    // Case 2: a split beside a popped pane joins that popped tree, and the grid is untouched.
    let d = created(&mut ws, split_msg(5, &b, Some(Dir::Down), None)).await;
    let (spaces, _) = layout(&mut ws).await;
    let space = &spaces[0];
    assert_eq!(space.popped.len(), 1);
    assert_eq!(pane_ids(&space.popped[0]), vec![b.clone(), d.clone()]);
    assert_eq!(pane_ids(&space.root), vec![a.clone(), c.clone()]);

    // Case 3: backgrounding a pane of a popped tree takes only that pane; its sibling stays.
    ok(&mut ws, set_site(6, &b, Backgrounded)).await;
    let (spaces, _) = layout(&mut ws).await;
    let space = &spaces[0];
    assert_eq!(pane_ids(&space.popped[0]), vec![d.clone()]);
    assert_eq!(space.backgrounded.len(), 1);
    assert_eq!(space.site_of(&b), Some(Backgrounded));

    // A backgrounded pane cannot be split or have a pane put beside it.
    let refused = call(&mut ws, split_msg(7, &b, Some(Dir::Right), None)).await;
    assert!(matches!(refused, ServerMsg::Error { .. }), "{refused:?}");

    // A popped pane is moved beside a grid pane with the ordinary move.
    ok(
        &mut ws,
        ClientMsg::PaneMove {
            req: Some(8),
            pane: d.clone(),
            to: wheel_proto::MoveTarget::Beside {
                pane: a.clone(),
                dir: Dir::Down,
            },
        },
    )
    .await;
    let (spaces, _) = layout(&mut ws).await;
    let space = &spaces[0];
    // Case 6: its tree lost its last pane, so the tree is gone.
    assert!(space.popped.is_empty(), "{:?}", space.popped);
    assert_eq!(space.site_of(&d), Some(Grid));

    // Create directly popped and directly backgrounded.
    let e = created(&mut ws, split_msg(9, &a, None, Some(Popped))).await;
    let f = created(&mut ws, split_msg(10, &a, None, Some(Backgrounded))).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces[0].site_of(&e), Some(Popped));
    assert_eq!(spaces[0].site_of(&f), Some(Backgrounded));
    let both = call(&mut ws, split_msg(11, &a, Some(Dir::Right), Some(Popped))).await;
    assert!(matches!(both, ServerMsg::Error { .. }), "{both:?}");

    // A backgrounded pane pops out; closing the last pane of a popped tree removes the tree.
    ok(&mut ws, set_site(12, &f, Popped)).await;
    ok(&mut ws, ClientMsg::PaneClose { req: Some(13), pane: f.clone(), force: false }).await;
    ok(&mut ws, ClientMsg::PaneClose { req: Some(14), pane: e.clone(), force: false }).await;
    let (spaces, _) = layout(&mut ws).await;
    assert!(spaces[0].popped.is_empty());
    assert!(spaces[0].site_of(&e).is_none() && spaces[0].site_of(&f).is_none());

    // Popping a space's only grid pane leaves the grid one new empty pane.
    let (spaces, _) = layout(&mut ws).await;
    let grid = pane_ids(&spaces[0].root);
    for (n, pane) in grid.iter().enumerate() {
        ok(&mut ws, set_site(20 + n as u64, pane, Backgrounded)).await;
    }
    let (spaces, _) = layout(&mut ws).await;
    assert!(
        matches!(&spaces[0].root, Node::Pane { kind: PaneKind::Empty { .. }, .. }),
        "{:?}",
        spaces[0].root
    );
    assert_eq!(spaces[0].backgrounded.len(), grid.len() + 1, "b was already in the tray");
}

/// Case 4: a backgrounded pane returns to its own space's grid where `panes.placement` puts a
/// split with no side.
#[tokio::test(flavor = "multi_thread")]
async fn a_returned_pane_is_placed_by_panes_placement() {
    use wheel_proto::PaneSite::{Backgrounded, Grid};
    let (url, _daemon) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    // A directory of its own: the project setting below writes a wheel.toml into it.
    let dir = std::env::temp_dir().join(format!("wheel-placement-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let space_id = created(&mut ws, new_space(dir.to_str().unwrap())).await;
    let (spaces, _) = layout(&mut ws).await;
    let a = first_pane(&spaces[0].root);
    let b = created(&mut ws, split_msg(2, &a, Some(Dir::Right), None)).await;
    let c = created(&mut ws, split_msg(3, &b, Some(Dir::Right), None)).await;
    let tray = created(&mut ws, split_msg(4, &a, None, Some(Backgrounded))).await;
    for (n, value) in ["dwindle", "off", "main-stack", "grid"].into_iter().enumerate() {
        let set = call(
            &mut ws,
            ClientMsg::SettingSet {
                req: Some(10 + n as u64),
                key: "panes.placement".into(),
                value: value.into(),
                space: Some(space_id.clone()),
                machine: false,
            },
        )
        .await;
        assert!(matches!(set, ServerMsg::Settings { .. }), "{set:?}");
        ok(&mut ws, set_site(30 + n as u64, &tray, Grid)).await;
        let (spaces, _) = layout(&mut ws).await;
        let space = &spaces[0];
        assert_eq!(space.site_of(&tray), Some(Grid), "{value}");
        assert!(space.backgrounded.is_empty(), "{value}");
        let mut grid = pane_ids(&space.root);
        grid.sort();
        let mut want = vec![a.clone(), b.clone(), c.clone(), tray.clone()];
        want.sort();
        assert_eq!(grid, want, "{value}: every pane is in the grid");
        assert_eq!(wheeld::spaces::panes(&space.root).last().unwrap().0, tray, "{value}: last in reading order");
        ok(&mut ws, set_site(40 + n as u64, &tray, Backgrounded)).await;
    }
    common::remove(&dir);
}

/// Case 5: popped trees and the tray are saved with the space and come back after a restart.
#[tokio::test(flavor = "multi_thread")]
async fn popped_trees_and_the_tray_survive_a_restart() {
    use wheel_proto::PaneSite::{Backgrounded, Popped};
    let dir = std::env::temp_dir().join(format!("wheel-sites-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let state_file = dir.join("spaces.json");
    let (url, first) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let a = first_pane(&spaces[0].root);
    let b = created(&mut ws, split_msg(2, &a, Some(Dir::Right), None)).await;
    let c = created(&mut ws, split_msg(3, &b, Some(Dir::Right), None)).await;
    ok(&mut ws, terminal(&b)).await;
    ok(&mut ws, set_site(4, &b, Popped)).await;
    let d = created(&mut ws, split_msg(5, &b, Some(Dir::Down), None)).await;
    ok(&mut ws, set_site(6, &c, Backgrounded)).await;
    let (before, _) = layout(&mut ws).await;
    drop(ws);
    first.abort();

    let (url, _) = start_daemon(Some(state_file)).await;
    let mut ws = connect(&url).await;
    let (after, terms) = layout(&mut ws).await;
    assert_eq!(after[0].popped.len(), 1);
    assert_eq!(pane_ids(&after[0].popped[0]), vec![b.clone(), d.clone()]);
    assert_eq!(after[0].site_of(&c), Some(Backgrounded));
    assert_eq!(pane_ids(&after[0].root), pane_ids(&before[0].root));
    let term = term_of(&after[0], &b);
    assert!(term.is_some(), "the popped terminal pane got a shell again");
    assert!(terms.iter().any(|t| Some(&t.id) == term.as_ref() && t.alive));
    common::remove(&dir);
}

/// Case 7: a backgrounded pane whose agent needs the person reports it, and stays in the tray.
#[tokio::test(flavor = "multi_thread")]
async fn a_backgrounded_pane_that_needs_the_person_still_says_so() {
    use wheel_proto::{PaneSite::Backgrounded, PaneStatus, ReportedStatus};
    let base = std::env::temp_dir().join(format!("wheel-sites-needs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    // A pane holds the resolved path, and macOS's temp directory is behind a symlink.
    let base = std::fs::canonicalize(base).unwrap();
    let work = base.join("work");
    let claude = base.join("claude-home");
    let project: String = work
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    std::fs::create_dir_all(claude.join("projects").join(&project)).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(claude.join("projects").join(&project).join(format!("{AGENT}.jsonl")), "{}").unwrap();
    let root = serde_json::json!({"node": "pane", "id": "p1", "kind": "terminal", "term": "t1",
        "cwd": work.to_string_lossy(),
        "agent": {"name": "claude", "conversation": AGENT, "home": claude.to_string_lossy()}});
    let state_file = saved_terminals(&base, root);
    let (url, _daemon) = start_daemon(Some(state_file)).await;
    let mut watcher = connect(&url).await;
    let mut ws = connect(&url).await;
    let other = created(&mut ws, split_msg(1, "p1", Some(Dir::Right), None)).await;
    ok(&mut ws, set_site(2, "p1", Backgrounded)).await;
    ok(
        &mut ws,
        ClientMsg::PaneReport {
            req: Some(3),
            pane: "p1".into(),
            status: ReportedStatus::NeedsYou,
            reason: None,
        },
    )
    .await;
    loop {
        if let ServerMsg::StatusChanged { pane, space_status, .. } = recv(&mut watcher).await {
            if pane.as_deref() == Some("p1") {
                assert_eq!(space_status, Some(PaneStatus::NeedsYou { waiting: 1, reason: None }));
                break;
            }
        }
    }
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces[0].status, Some(PaneStatus::NeedsYou { waiting: 1, reason: None }));
    assert_eq!(spaces[0].site_of("p1"), Some(Backgrounded), "it was not moved");
    assert_eq!(pane_ids(&spaces[0].root), vec![other]);
    common::remove(&base);
}

/// A space whose grid is one empty pane but whose tray holds a pane is not empty: an `if_empty`
/// close shows the tray's pane in the grid and leaves the space.
#[tokio::test(flavor = "multi_thread")]
async fn an_if_empty_close_shows_a_backgrounded_pane_in_the_grid() {
    use wheel_proto::PaneSite::{Backgrounded, Grid};
    let (url, _daemon) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let space = created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let only = first_pane(&spaces[0].root);
    ok(&mut ws, set_site(2, &only, Backgrounded)).await;
    let reply = call(
        &mut ws,
        ClientMsg::SpaceClose {
            req: Some(3),
            id: space.clone(),
            if_empty: true,
        },
    )
    .await;
    assert!(!matches!(reply, ServerMsg::Error { .. }), "{reply:?}");
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces.len(), 1, "the space stays");
    assert_eq!(spaces[0].site_of(&only), Some(Grid));
    assert!(spaces[0].backgrounded.is_empty());
}

/// Closing the last grid pane while panes are backgrounded shows them in the grid, not a new empty pane.
#[tokio::test(flavor = "multi_thread")]
async fn closing_the_last_grid_pane_shows_the_backgrounded_panes() {
    use wheel_proto::PaneSite::{Backgrounded, Grid};
    let (url, _daemon) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let only = first_pane(&spaces[0].root);
    ok(&mut ws, set_site(2, &only, Backgrounded)).await;
    let (spaces, _) = layout(&mut ws).await;
    let grid = first_pane(&spaces[0].root);
    assert_ne!(grid, only);
    ok(&mut ws, ClientMsg::PaneClose { req: Some(3), pane: grid, force: false }).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces.len(), 1);
    assert_eq!(spaces[0].site_of(&only), Some(Grid));
    assert!(spaces[0].backgrounded.is_empty());
}

/// `pane_open` and `pane_run` take a site: the new pane is made popped out or in the tray, not
/// beside the pane they name, and a side with a site is refused.
#[tokio::test(flavor = "multi_thread")]
async fn pane_open_and_pane_run_create_a_pane_popped_out_or_backgrounded() {
    use wheel_proto::PaneSite::{Backgrounded, Popped};
    let (url, _daemon) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let a = first_pane(&spaces[0].root);
    let open = |req: u64, dir: Option<Dir>, site| ClientMsg::PaneOpen { reuse: false, files: None,
        home: None,
        req: Some(req),
        pane: a.clone(),
        dir,
        url: Some("https://example.com/".into()),
        artifact: None,
        scope: None,
        focus: false,
        site,
    };
    let popped = created(&mut ws, open(2, None, Some(Popped))).await;
    let run = ClientMsg::PaneRun {
        req: Some(3),
        pane: a.clone(),
        command: "true".into(),
        focus: false,
        site: Some(Backgrounded),
        exec: false,
    };
    let tray = created(&mut ws, run).await;
    let (spaces, _) = layout(&mut ws).await;
    let space = &spaces[0];
    assert_eq!(pane_ids(&space.root), vec![a.clone()]);
    assert_eq!(space.site_of(&popped), Some(Popped));
    assert_eq!(space.site_of(&tray), Some(Backgrounded));
    let refused = call(&mut ws, open(4, Some(Dir::Right), Some(Popped))).await;
    assert!(matches!(refused, ServerMsg::Error { .. }), "{refused:?}");
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(spaces[0].popped.len(), 1, "a refused open leaves no pane");
}

fn plugin_manifest(id: &str) -> String {
    format!(
        "[plugin]\nid = \"{id}\"\nversion = \"1.0.0\"\n\n[[pane]]\nid = \"main\"\ntitle = \"Main\"\nscript = \"main.luau\"\n"
    )
}

fn set_plugin(pane: &str, plugin: Option<(&str, &str)>) -> ClientMsg {
    ClientMsg::PaneSetKind {
        files: None,
        home: None,
        req: Some(40),
        pane: pane.into(),
        kind: NewPaneKind::Plugin,
        artifact: None,
        scope: None,
        url: None,
        plugin: plugin.map(|(plugin, pane)| wheel_proto::PluginPaneRef {
            plugin: plugin.into(),
            pane: pane.into(),
        }),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_pane_resolves_serves_its_script_and_pushes_a_save() {
    let dir = std::env::temp_dir().join(format!("wheel-plugin-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (space_a, space_b) = (dir.join("a"), dir.join("b"));
    let package = space_a.join(".wheel/plugins/demo");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::create_dir_all(&space_b).unwrap();
    std::fs::write(package.join("wheel-plugin.toml"), plugin_manifest("demo")).unwrap();
    std::fs::write(package.join("main.luau"), "-- one").unwrap();
    let inst = dir.join("inst");
    std::fs::create_dir_all(&inst).unwrap();
    // A space holds its folder resolved through symlinks, as the temporary directory is.
    let (space_a, space_b) = (space_a.canonicalize().unwrap(), space_b.canonicalize().unwrap());
    let (url, _daemon) = start_daemon(Some(inst.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    let id_of = |spaces: &[SpaceInfo], cwd: &std::path::Path| {
        spaces
            .iter()
            .find(|s| s.first_cwd() == cwd.to_str())
            .unwrap()
            .clone()
    };
    created(&mut ws, new_space(space_a.to_str().unwrap())).await;
    let (spaces, _) = layout(&mut ws).await;
    let a = id_of(&spaces, &space_a);
    created(&mut ws, new_space(space_b.to_str().unwrap())).await;
    let (spaces, _) = layout(&mut ws).await;
    let b = id_of(&spaces, &space_b);

    // Listing: the project plugin only in its own space; the built-in everywhere.
    let ids = |reply: ServerMsg| match reply {
        ServerMsg::Plugins { plugins, .. } => plugins.into_iter().map(|p| p.id).collect::<Vec<_>>(),
        other => panic!("expected plugins, got {other:?}"),
    };
    let in_a = ids(call(&mut ws, ClientMsg::PluginLs { req: Some(41), space: Some(a.id.clone()), pane: None, dir: None }).await);
    let in_b = ids(call(&mut ws, ClientMsg::PluginLs { req: Some(42), space: Some(b.id.clone()), pane: None, dir: None }).await);
    assert_eq!(in_a, ["demo", "sample"]);
    assert_eq!(in_b, ["sample"]);
    let by_pane = ids(call(&mut ws, ClientMsg::PluginLs { req: Some(43), space: None, pane: Some(first_pane(&a.root)), dir: None }).await);
    assert_eq!(by_pane, ["demo", "sample"], "a pane alone names its project");

    // Setting the kind is checked against the pane's own space.
    let pane_a = first_pane(&a.root);
    let pane_b = first_pane(&b.root);
    for bad in [
        set_plugin(&pane_a, None),
        set_plugin(&pane_a, Some(("ghost", "main"))),
        set_plugin(&pane_a, Some(("demo", "ghost"))),
        set_plugin(&pane_b, Some(("demo", "main"))),
    ] {
        assert!(matches!(call(&mut ws, bad).await, ServerMsg::Error { .. }));
    }
    let mut other_kind = terminal(&pane_a);
    if let ClientMsg::PaneSetKind { plugin, .. } = &mut other_kind {
        *plugin = Some(wheel_proto::PluginPaneRef { plugin: "demo".into(), pane: "main".into() });
    }
    assert!(matches!(call(&mut ws, other_kind).await, ServerMsg::Error { .. }));
    ok(&mut ws, set_plugin(&pane_a, Some(("demo", "main")))).await;
    let (spaces, _) = layout(&mut ws).await;
    assert!(matches!(
        find_kind(&id_of(&spaces, &space_a).root, &pane_a),
        Some(PaneKind::Plugin { plugin, pane, .. }) if plugin == "demo" && pane == "main"
    ));
    // The pane's title is the manifest's title for it.
    let title_of = |spaces: &[SpaceInfo]| name_and_title_of(&id_of(spaces, &space_a).root, &pane_a).and_then(|(_, t)| t);
    assert_eq!(title_of(&spaces).as_deref(), Some("Main"));

    // The script is read now; a pane that is not a plugin pane is refused.
    match call(&mut ws, ClientMsg::PluginSource { req: Some(43), pane: pane_a.clone() }).await {
        ServerMsg::PluginSource { chunk, source, .. } => {
            assert_eq!((chunk.as_str(), source.as_str()), ("demo/main.luau", "-- one"));
        }
        other => panic!("expected plugin_source, got {other:?}"),
    }
    // A mirror of the plugin pane reads its source's script, resolved in the source's space.
    let mirror = match call(&mut ws, ClientMsg::PaneMirror { req: Some(46), source: pane_a.clone(), space: a.id.clone() }).await {
        ServerMsg::Created { id, .. } => id,
        other => panic!("{other:?}"),
    };
    match call(&mut ws, ClientMsg::PluginSource { req: Some(47), pane: mirror.clone() }).await {
        ServerMsg::PluginSource { chunk, .. } => assert_eq!(chunk, "demo/main.luau"),
        other => panic!("a mirror of a plugin pane got {other:?}"),
    }
    ok(&mut ws, ClientMsg::PaneClose { req: Some(48), pane: mirror, force: false }).await;
    assert!(matches!(
        call(&mut ws, ClientMsg::PluginSource { req: Some(44), pane: pane_b.clone() }).await,
        ServerMsg::Error { .. }
    ));

    // A save, by rename as editors do, reaches the connection unasked.
    let staged = package.join(".main.luau.tmp");
    std::fs::write(&staged, "-- two").unwrap();
    std::fs::rename(&staged, package.join("main.luau")).unwrap();
    next_push(&mut ws, &pane_a, "-- two").await;

    // A new module in a subfolder, and then a save of it, each reach the connection with the
    // script unchanged.
    std::fs::create_dir_all(package.join("lib")).unwrap();
    std::fs::write(package.join("lib/ui.luau"), "return 1").unwrap();
    let (source, modules) = next_push_modules(&mut ws, &pane_a).await;
    assert_eq!(source, "-- two");
    assert_eq!(modules.get("lib/ui.luau").map(String::as_str), Some("return 1"));
    std::fs::write(package.join("lib/ui.luau"), "return 2").unwrap();
    let (_, modules) = next_push_modules(&mut ws, &pane_a).await;
    assert_eq!(modules.get("lib/ui.luau").map(String::as_str), Some("return 2"));
    match call(&mut ws, ClientMsg::PluginSource { req: Some(45), pane: pane_a.clone() }).await {
        ServerMsg::PluginSource { modules, .. } => {
            assert_eq!(modules.keys().collect::<Vec<_>>(), ["lib/ui.luau"]);
        }
        other => panic!("expected plugin_source, got {other:?}"),
    }

    // A new title in the manifest becomes the pane's title.
    std::fs::write(package.join("wheel-plugin.toml"), plugin_manifest("demo").replace("\"Main\"", "\"Renamed\"")).unwrap();
    let renamed = tokio::time::timeout(common::HANG, async {
        loop {
            if let ServerMsg::Spaces { spaces, .. } = recv(&mut ws).await {
                if title_of(&spaces).as_deref() == Some("Renamed") {
                    return;
                }
            }
        }
    });
    assert!(renamed.await.is_ok(), "no layout carried the manifest's new title");
    // The pane's script record changed with its title, so clients are sent it again.
    next_push(&mut ws, &pane_a, "-- two").await;

    // Another plugin pane in the same pane takes that pane's title.
    ok(&mut ws, set_plugin(&pane_a, Some(("sample", "counter")))).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(title_of(&spaces).as_deref(), Some("Sample counter"));
    common::remove(&dir);
}

/// The next `views_changed` for `space` whose view ids are `ids`.
async fn next_views(ws: &mut Ws, space: &str, ids: &[&str]) -> Vec<wheel_proto::ViewInfo> {
    tokio::time::timeout(common::HANG, async {
        loop {
            if let ServerMsg::ViewsChanged { space: s, views } = recv(ws).await {
                if s == space && views.iter().map(|v| v.id.as_str()).eq(ids.iter().copied()) {
                    return views;
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no views_changed for {space} listing {ids:?}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_view_is_listed_per_space_and_runs_as_a_pane_script() {
    let dir = std::env::temp_dir().join(format!("wheel-view-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (space_a, space_b) = (dir.join("a"), dir.join("b"));
    std::fs::create_dir_all(&space_a).unwrap();
    std::fs::create_dir_all(&space_b).unwrap();
    let inst = dir.join("inst");
    std::fs::create_dir_all(&inst).unwrap();
    let (space_a, space_b) = (space_a.canonicalize().unwrap(), space_b.canonicalize().unwrap());
    let (url, _daemon) = start_daemon(Some(inst.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(space_a.to_str().unwrap())).await;
    created(&mut ws, new_space(space_b.to_str().unwrap())).await;
    let (spaces, _) = layout(&mut ws).await;
    let id_of = |cwd: &std::path::Path| {
        spaces
            .iter()
            .find(|s| s.first_cwd() == cwd.to_str())
            .unwrap()
            .id
            .clone()
    };
    let (a, b) = (id_of(&space_a), id_of(&space_b));

    // A package with a view, added to space a's project while wheeld runs, reaches the client.
    let package = space_a.join(".wheel/plugins/board");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("main.luau"), "-- one").unwrap();
    std::fs::write(
        package.join("wheel-plugin.toml"),
        "[plugin]\nid = \"board\"\nversion = \"1\"\n\n[[view]]\nid = \"main\"\ntitle = \"Board\"\nicon = \"square.grid.3x3\"\nscript = \"main.luau\"\nreads = [\"wheel.spaces\"]\nbadge = \"wheel.spaces\"\n",
    )
    .unwrap();
    let views = next_views(&mut ws, &a, &["main"]).await;
    let address = format!("view:{a}/board/main");
    assert_eq!(
        (views[0].plugin.as_str(), views[0].title.as_str(), views[0].icon.as_str(), views[0].badge.as_deref(), views[0].address.as_str()),
        ("board", "Board", "square.grid.3x3", Some("wheel.spaces"), address.as_str())
    );
    // `status` carries every space's list: space b offers no view.
    match call(&mut ws, ClientMsg::Status { req: Some(60) }).await {
        ServerMsg::Status { views, .. } => {
            assert_eq!(views.get(&a).map(Vec::len), Some(1), "{views:?}");
            assert!(views.get(&b).is_some_and(Vec::is_empty), "{views:?}");
        }
        other => panic!("expected status, got {other:?}"),
    }

    // Its script is served by its address, as a pane's by its id; space b has no such view.
    match call(&mut ws, ClientMsg::PluginSource { req: Some(61), pane: address.clone() }).await {
        ServerMsg::PluginSource { pane, plugin, plugin_pane, chunk, source, .. } => {
            assert_eq!((pane.as_str(), plugin.as_str(), plugin_pane.as_str()), (address.as_str(), "board", "main"));
            assert_eq!((chunk.as_str(), source.as_str()), ("board/main.luau", "-- one"));
        }
        other => panic!("expected plugin_source, got {other:?}"),
    }
    for (req, pane) in [(62, format!("view:{b}/board/main")), (63, format!("view:{a}/board/nope")), (64, "view:s999/board/main".to_string())] {
        let refused = call(&mut ws, ClientMsg::PluginSource { req: Some(req), pane: pane.clone() }).await;
        assert!(matches!(refused, ServerMsg::Error { .. }), "{pane}: {refused:?}");
    }

    // Its feeds and actions are checked against the view's own reads and actions.
    let subscribe = |req, feed: &str| ClientMsg::FeedSubscribe { req: Some(req), pane: address.clone(), feed: feed.into(), params: serde_json::Value::Null };
    assert!(matches!(call(&mut ws, subscribe(65, "wheel.spaces")).await, ServerMsg::FeedUpdate { value: Some(_), .. }));
    match call(&mut ws, subscribe(66, "wheel.panes")).await {
        ServerMsg::Error { message, .. } => assert!(message.contains("may not read wheel.panes"), "{message}"),
        other => panic!("a feed outside the view's reads was granted: {other:?}"),
    }
    let act = ClientMsg::PluginAction { req: Some(67), pane: address.clone(), action: "board.go".into(), args: serde_json::Value::Null };
    match call(&mut ws, act).await {
        ServerMsg::Error { message, .. } => assert!(message.contains("may not invoke board.go"), "{message}"),
        other => panic!("an action outside the view's actions ran: {other:?}"),
    }

    // A save of its script reaches the connection unasked, under its address.
    std::fs::write(package.join("main.luau"), "-- two").unwrap();
    next_push(&mut ws, &address, "-- two").await;
    // A script that cannot be read for a moment (moved away), then can again, is sent once it can.
    std::fs::rename(package.join("main.luau"), package.join("away.luau")).unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    std::fs::write(package.join("main.luau"), "-- three").unwrap();
    next_push(&mut ws, &address, "-- three").await;

    // It embeds an artifact of its space as a pane does; an address its space does not list gets none.
    std::fs::create_dir_all(space_a.join("notes")).unwrap();
    std::fs::write(space_a.join("notes/index.html"), "<p>notes</p>").unwrap();
    std::fs::write(space_a.join("wheel.toml"), "[artifacts.notes]\npath = 'notes'\n").unwrap();
    let embed = |req, pane: &str| ClientMsg::PluginEmbed { req: Some(req), pane: pane.into(), artifact: "notes".into() };
    let page = match call(&mut ws, embed(68, &address)).await {
        ServerMsg::PluginEmbed { id, .. } => id,
        other => panic!("expected plugin_embed, got {other:?}"),
    };
    let addr = url.trim_start_matches("ws://").split('/').next().unwrap().to_string();
    let (status, _) = http_get(&addr, &format!("/artifacts/{page}/"), &format!("Authorization: Bearer {TOKEN}\r\n")).await;
    assert_eq!(status, 200, "the view's embed page is served");
    assert!(matches!(call(&mut ws, embed(69, &format!("view:{a}/board/nope"))).await, ServerMsg::Error { .. }));

    // Removing the package removes the view, and ends its embedded page.
    std::fs::remove_dir_all(&package).unwrap();
    next_views(&mut ws, &a, &[]).await;
    let (status, _) = http_get(&addr, &format!("/artifacts/{page}/"), &format!("Authorization: Bearer {TOKEN}\r\n")).await;
    assert_eq!(status, 404, "the view's embed page outlived the view");
    common::remove(&dir);
}

#[tokio::test]
async fn a_plugin_address_reads_a_machine_plugins_feeds_by_its_panes_grants() {
    let dir = std::env::temp_dir().join(format!("wheel-plugin-address-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let inst = dir.join("inst");
    // A machine package: what a pane on another server reads through a client, with no pane here.
    let package = inst.join("plugins/board");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("main.luau"), "-- board").unwrap();
    std::fs::write(
        package.join("wheel-plugin.toml"),
        "[plugin]\nid = \"board\"\nversion = \"1\"\n\n[[pane]]\nid = \"main\"\ntitle = \"Board\"\nscript = \"main.luau\"\nreads = [\"wheel.spaces\", \"wheel.store\"]\nactions = [\"wheel.store.put\"]\n",
    )
    .unwrap();
    let (url, _daemon) = start_daemon(Some(inst.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    let address = wheel_proto::plugin_address("board", "main");
    let subscribe = |req, pane: &str, feed: &str| ClientMsg::FeedSubscribe { req: Some(req), pane: pane.into(), feed: feed.into(), params: serde_json::Value::Null };

    // A feed the entry reads is granted; one it does not read is refused, as for a pane.
    assert!(matches!(call(&mut ws, subscribe(70, &address, "wheel.spaces")).await, ServerMsg::FeedUpdate { value: Some(_), .. }));
    match call(&mut ws, subscribe(71, &address, "wheel.panes")).await {
        ServerMsg::Error { message, .. } => assert!(message.contains("may not read wheel.panes"), "{message}"),
        other => panic!("a feed outside the entry's reads was granted: {other:?}"),
    }
    // An action the entry does not list is refused.
    let act = |req, action: &str| ClientMsg::PluginAction { req: Some(req), pane: address.clone(), action: action.into(), args: serde_json::Value::Null };
    match call(&mut ws, act(72, "board.go")).await {
        ServerMsg::Error { message, .. } => assert!(message.contains("may not invoke board.go"), "{message}"),
        other => panic!("an action outside the entry's actions ran: {other:?}"),
    }
    // The store keeps values for a pane or a space, which an address has none of here, even when its entry grants it.
    match call(&mut ws, subscribe(73, &address, "wheel.store")).await {
        ServerMsg::Error { message, .. } => assert!(message.contains("plugin address has no pane or space"), "{message}"),
        other => panic!("an address read the store: {other:?}"),
    }
    match call(&mut ws, act(74, "wheel.store.put")).await {
        ServerMsg::Error { message, .. } => assert!(message.contains("plugin address has no pane or space"), "{message}"),
        other => panic!("an address wrote the store: {other:?}"),
    }
    // An entry or a plugin this machine does not have is refused.
    for (req, pane) in [(75, wheel_proto::plugin_address("board", "nope")), (76, wheel_proto::plugin_address("nope", "main"))] {
        assert!(matches!(call(&mut ws, subscribe(req, &pane, "wheel.spaces")).await, ServerMsg::Error { .. }), "{pane}");
    }
    common::remove(&dir);
}

/// Send `msg` and read frames until the reply to `req` and an unasked `plugin_source` of `want`
/// for `pane` have both come, in either order; returns the reply's source.
async fn reply_and_push(ws: &mut Ws, msg: ClientMsg, req: u64, pane: &str, want: &str) -> String {
    ws.send(Message::Text(serde_json::to_string(&msg).unwrap().into()))
        .await
        .unwrap();
    let (mut reply, mut pushed) = (None, None);
    let both = async {
        while reply.is_none() || pushed.is_none() {
            if let ServerMsg::PluginSource { req: r, pane: p, source, .. } = recv(ws).await {
                match r {
                    Some(r) if r == req => reply = Some(source),
                    None if p == pane && source == want => pushed = Some(source),
                    _ => {}
                }
            }
        }
    };
    tokio::time::timeout(common::HANG, both)
        .await
        .expect("both the reply and the push arrived");
    reply.unwrap()
}

/// The next unasked `plugin_source` for `pane`: its source and modules.
async fn next_push_modules(ws: &mut Ws, pane: &str) -> (String, std::collections::BTreeMap<String, String>) {
    tokio::time::timeout(common::HANG, async {
        loop {
            if let ServerMsg::PluginSource { req: None, pane: p, source, modules, .. } = recv(ws).await {
                if p == pane {
                    return (source, modules);
                }
            }
        }
    })
    .await
    .expect("a push arrived")
}

/// Wait for an unasked `plugin_source` for `pane` whose source contains `want`, and return it. An
/// earlier save can still be on its way: wheeld sends a script again once it has settled.
async fn next_push(ws: &mut Ws, pane: &str, want: &str) -> String {
    let mut seen = Vec::new();
    let wanted = async {
        loop {
            if let ServerMsg::PluginSource { req: None, pane: p, source, .. } = recv(ws).await {
                if p == pane {
                    if source.contains(want) {
                        return source;
                    }
                    seen.push(source);
                }
            }
        }
    };
    let found = tokio::time::timeout(common::HANG, wanted).await;
    found.unwrap_or_else(|_| panic!("no push of {want:?} for {pane}; pushed: {seen:?}"))
}

/// Set up a daemon with one space at `<dir>/a` whose pane shows `plugin`/`plugin_pane`.
async fn plugin_space(dir: &std::path::Path, plugin: (&str, &str)) -> (Ws, common::Daemon, String) {
    let (ws, daemon, pane, _) = plugin_space_at(dir, plugin).await;
    (ws, daemon, pane)
}

/// [`plugin_space`], and the daemon's `host:port`.
async fn plugin_space_at(dir: &std::path::Path, plugin: (&str, &str)) -> (Ws, common::Daemon, String, String) {
    let space = dir.join("a");
    std::fs::create_dir_all(&space).unwrap();
    let inst = dir.join("inst");
    std::fs::create_dir_all(&inst).unwrap();
    let (url, daemon) = start_daemon_logging(Some(inst.join("spaces.json")), inst.join("wheeld.log").to_string_lossy().into_owned()).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(space.to_str().unwrap())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    ok(&mut ws, set_plugin(&pane, Some(plugin))).await;
    let addr = url.trim_start_matches("ws://").split('/').next().unwrap().to_string();
    (ws, daemon, pane, addr)
}

/// `pane_data` gives the feeds a plugin pane's script reads, with their values, with no client
/// attached; a feed a connection reads for the pane beyond those is listed too, marked open.
#[tokio::test(flavor = "multi_thread")]
async fn pane_data_gives_what_a_plugin_pane_reads_with_no_client() {
    let dir = std::env::temp_dir().join(format!("wheel-pane-data-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let package = dir.join("a/.wheel/plugins/demo");
    std::fs::create_dir_all(&package).unwrap();
    let manifest = format!("{}reads = [\"wheel.panes\", \"wheel.spaces\"]\n", plugin_manifest("demo"));
    std::fs::write(package.join("wheel-plugin.toml"), manifest).unwrap();
    // A wheel.toml makes the folder its own project, whatever sits above the temporary directory.
    std::fs::write(dir.join("a/wheel.toml"), "").unwrap();
    std::fs::write(
        package.join("main.luau"),
        r#"return { view = function(_, data) data.feed("wheel.panes", { n = 1 }) return ui.Text("x") end }"#,
    )
    .unwrap();
    let (mut ws, _daemon, pane) = plugin_space(&dir, ("demo", "main")).await;
    let ask = |pane: &str| ClientMsg::PaneData { req: Some(70), pane: pane.into() };

    let ServerMsg::PaneData { data, .. } = call(&mut ws, ask(&pane)).await else { panic!("expected pane_data") };
    assert_eq!((data.plugin.as_str(), data.plugin_pane.as_str()), ("demo", "main"));
    let [feed] = data.feeds.as_slice() else { panic!("expected one feed, got {:?}", data.feeds) };
    assert_eq!((feed.feed.as_str(), feed.open, feed.error.as_deref()), ("wheel.panes", false, None));
    assert!(feed.value.as_ref().unwrap().to_string().contains(&pane), "{:?}", feed.value);

    // A second connection reads another feed for the pane, as a client drawing another state would.
    let subscribe = ClientMsg::FeedSubscribe {
        req: Some(71),
        pane: pane.clone(),
        feed: "wheel.spaces".into(),
        params: serde_json::json!({}),
    };
    assert!(matches!(call(&mut ws, subscribe).await, ServerMsg::FeedUpdate { .. }));
    let ServerMsg::PaneData { data, .. } = call(&mut ws, ask(&pane)).await else { panic!("expected pane_data") };
    let read: Vec<_> = data.feeds.iter().map(|f| (f.feed.as_str(), f.open, f.value.is_some())).collect();
    assert_eq!(read, [("wheel.panes", false, true), ("wheel.spaces", true, true)]);

    // The iPhone writes the script's 1 as `1`, not `1.0`: the same feed, listed once.
    let same = ClientMsg::FeedSubscribe {
        req: Some(72),
        pane: pane.clone(),
        feed: "wheel.panes".into(),
        params: serde_json::json!({"n": 1}),
    };
    assert!(matches!(call(&mut ws, same).await, ServerMsg::FeedUpdate { .. }));
    let ServerMsg::PaneData { data, .. } = call(&mut ws, ask(&pane)).await else { panic!("expected pane_data") };
    let read: Vec<_> = data.feeds.iter().map(|f| (f.feed.as_str(), f.open)).collect();
    assert_eq!(read, [("wheel.panes", true), ("wheel.spaces", true)]);

    let refused = call(&mut ws, ask("p999999")).await;
    assert!(matches!(refused, ServerMsg::Error { .. }), "{refused:?}");
    common::remove(&dir);
}

/// Every feed is subscribed before any is waited for, so one a backend is slow to answer takes no
/// time from the others. This backend sends `first`'s value only once `second` is subscribed.
#[tokio::test(flavor = "multi_thread")]
async fn pane_data_subscribes_every_feed_before_it_waits_for_one() {
    let dir = std::env::temp_dir().join(format!("wheel-pane-data-wait-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let package = dir.join("a/.wheel/plugins/demo");
    std::fs::create_dir_all(&package).unwrap();
    let manifest = format!(
        "{}reads = [\"demo.*\"]\n\n[backend]\ncommand = \"exec python3 backend.py\"\n",
        plugin_manifest("demo")
    );
    std::fs::write(package.join("wheel-plugin.toml"), manifest).unwrap();
    std::fs::write(dir.join("a/wheel.toml"), "").unwrap();
    std::fs::write(
        package.join("backend.py"),
        r#"import json, sys

def send(message):
    body = json.dumps(dict(message, jsonrpc="2.0")).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()

while True:
    length = 0
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            sys.exit()
        if not line.strip():
            break
        name, _, value = line.decode().partition(":")
        if name.lower() == "content-length":
            length = int(value)
    message = json.loads(sys.stdin.buffer.read(length))
    method = message.get("method")
    if method == "initialize":
        send({"id": message["id"], "result": {"feeds": ["first", "second"], "actions": []}})
    elif method == "feed/subscribe" and message["params"]["feed"] == "second":
        for feed in ("first", "second"):
            send({"method": "feed/update", "params": {"feed": feed, "params": {}, "value": feed}})
"#,
    )
    .unwrap();
    std::fs::write(
        package.join("main.luau"),
        r#"return { view = function(_, data) data.feed("demo.first", {}) data.feed("demo.second", {}) return ui.Text("x") end }"#,
    )
    .unwrap();
    let (mut ws, _daemon, pane) = plugin_space(&dir, ("demo", "main")).await;

    let reply = call(&mut ws, ClientMsg::PaneData { req: Some(70), pane }).await;
    let ServerMsg::PaneData { data, .. } = reply else { panic!("expected pane_data, got {reply:?}") };
    let read: Vec<_> = data.feeds.iter().map(|f| (f.value.clone(), f.error.clone())).collect();
    assert_eq!(read, [(Some("first".into()), None), (Some("second".into()), None)]);
    common::remove(&dir);
}

/// A backend that serves its pane's page on `WHEEL_PLUGIN_PORT` and an action over JSON-RPC.
/// `/crash` ends it; `/headers` answers the request headers it saw; `/feed` is an event stream.
const PAGE_BACKEND: &str = r#"import json, os, sys, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

CHUNK = 20000
got = threading.Semaphore(0)
left = threading.Event()

class Pages(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass
    def answer(self, body, kind="text/html"):
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def do_GET(self):
        if self.path == "/web/index.html":
            self.answer(b"<p>pid %d</p>" % os.getpid())
        elif self.path.startswith("/headers"):
            self.answer(json.dumps({"path": self.path, "keyed": self.headers["Wheel-Key"] == os.environ["WHEEL_PLUGIN_KEY"], "headers": {k.lower(): v for k, v in self.headers.items()}}).encode(), "application/json")
        elif self.path == "/feed":
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            self.wfile.write(b"data: first\n\n")
            self.wfile.flush()
            threading.Event().wait()
        elif self.path == "/video":
            # Never ends: a chunk goes out only once the page has the one before, which it says at /got.
            self.protocol_version = "HTTP/1.1"
            self.send_response(200)
            self.send_header("Content-Type", "video/mp4")
            self.send_header("Transfer-Encoding", "chunked")
            self.end_headers()
            n = 0
            try:
                while True:
                    chunk = bytes([n % 251]) * CHUNK
                    self.wfile.write(b"%x\r\n" % CHUNK + chunk + b"\r\n")
                    self.wfile.flush()
                    n += 1
                    got.acquire(timeout=0.2 if n > 20 else 30)
            except OSError:
                left.set()
        elif self.path == "/got":
            got.release()
            self.answer(b"ok")
        elif self.path == "/left":
            self.answer(b"left %s" % str(left.wait(10)).encode())
        elif self.path == "/crash":
            os._exit(3)
        else:
            self.send_error(404)
    def do_POST(self):
        self.answer(b"posted " + self.rfile.read(int(self.headers["Content-Length"])))

server = ThreadingHTTPServer(("127.0.0.1", int(os.environ["WHEEL_PLUGIN_PORT"])), Pages)
threading.Thread(target=server.serve_forever, daemon=True).start()

def send(message):
    body = json.dumps(dict(message, jsonrpc="2.0")).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()

while True:
    length = 0
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            sys.exit()
        if not line.strip():
            break
        name, _, value = line.decode().partition(":")
        if name.lower() == "content-length":
            length = int(value)
    message = json.loads(sys.stdin.buffer.read(length))
    if message.get("method") == "initialize":
        send({"id": message["id"], "result": {"feeds": [], "actions": ["go"]}})
    elif message.get("method") == "action/invoke":
        send({"id": message["id"], "result": {"went": message["params"]["args"]}})
"#;

fn page_manifest(rest: &str) -> String {
    format!("[plugin]\nid = \"demo\"\nversion = \"1.0.0\"\n\n[[pane]]\nid = \"main\"\ntitle = \"Main\"\npage = \"web/index.html\"\n{rest}")
}

/// A new folder with the plugin `demo` in the project `a`, whose pane names `web/index.html`.
fn page_plugin(name: &str, manifest: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("wheel-plugin-page-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let package = dir.join("a/.wheel/plugins/demo");
    std::fs::create_dir_all(package.join("web")).unwrap();
    std::fs::write(dir.join("a/wheel.toml"), "").unwrap();
    std::fs::write(package.join("wheel-plugin.toml"), manifest).unwrap();
    std::fs::write(package.join("backend.py"), PAGE_BACKEND).unwrap();
    std::fs::write(package.join("web/index.html"), "<p>from the folder</p>").unwrap();
    (dir, package)
}

/// Whether the next `pane_reload` for `pane` comes within `wait`.
async fn reloads_within(ws: &mut Ws, pane: &str, wait: Duration) -> bool {
    tokio::time::timeout(wait, async {
        loop {
            if matches!(recv(ws).await, ServerMsg::PaneReload { pane: p, .. } if p == pane) {
                return;
            }
        }
    })
    .await
    .is_ok()
}

/// A plugin's page links the same `.wheel/` files as an artifact's: it gets the same bytes, and an
/// edit in the page-files folder reloads it while it shows that page, and only when it linked the file.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_in_the_page_files_folder_reloads_the_plugin_pages_that_link_the_file() {
    let (dir, package) = page_plugin("page-files", &page_manifest("\n[backend]\ncommand = \"exec python3 backend.py\"\n"));
    std::fs::create_dir_all(dir.join("a/site")).unwrap();
    std::fs::write(dir.join("a/site/index.html"), "<p>site</p>").unwrap();
    register(&dir.join("a"), "site", std::path::Path::new("site"), "");
    let (mut ws, _daemon, styled, addr) = plugin_space_at(&dir, ("demo", "main")).await;
    let plain = split(&mut ws, &styled, Dir::Right).await;
    ok(&mut ws, set_plugin(&plain, Some(("demo", "main")))).await;
    let artifact = split(&mut ws, &plain, Dir::Right).await;
    let site = ClientMsg::PaneSetKind {
        files: None,
        home: None,
        req: Some(10),
        pane: artifact.clone(),
        kind: NewPaneKind::Web,
        artifact: Some("site".into()),
        scope: None,
        url: None,
        plugin: None,
    };
    ok(&mut ws, site).await;
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let css = |pane: &str| format!("/artifacts/{pane}/.wheel/wheel.css");
    let body = |response: String| response.split_once("\r\n\r\n").unwrap().1.to_string();
    let (status, of_plugin) = http_get(&addr, &css(&styled), &bearer).await;
    assert_eq!(status, 200, "{of_plugin}");
    assert!(of_plugin.contains("content-type: text/css"), "{of_plugin}");
    let (status, of_artifact) = http_get(&addr, &css(&artifact), &bearer).await;
    assert_eq!(status, 200, "{of_artifact}");
    let of_plugin = body(of_plugin);
    assert!(of_plugin.contains(".counts") && of_plugin == body(of_artifact), "a plugin's page and an artifact's got different bytes");
    assert_eq!(http_get(&addr, &css(&styled), "").await.0, 401);
    assert_eq!(http_get(&addr, &format!("/artifacts/{plain}/.wheel/client.js"), &bearer).await.0, 200);

    let both = std::collections::BTreeSet::from([styled.clone(), artifact.clone()]);
    let set = |panes: Vec<String>| panes.into_iter().collect::<std::collections::BTreeSet<_>>();
    let file = dir.join("inst/page-files/wheel.css");
    // The files just written can reload a pane once: let that pass.
    while tokio::time::timeout(Duration::from_secs(3), recv(&mut ws)).await.is_ok() {}
    std::fs::write(&file, "body { color: red }").unwrap();
    assert_eq!(set(reloads(&mut ws).await), both);
    let (_, edited) = http_get(&addr, &css(&styled), &bearer).await;
    assert_eq!(body(edited), "body { color: red }");

    // Showing the same page again leaves the client's page loaded, so it is still reloaded.
    ok(&mut ws, set_plugin(&styled, Some(("demo", "main")))).await;
    while tokio::time::timeout(Duration::from_secs(3), recv(&mut ws)).await.is_ok() {}
    std::fs::write(&file, "body { color: blue }").unwrap();
    assert_eq!(set(reloads(&mut ws).await), both, "after the same page was set again");

    // Once the manifest names a script the pane links nothing, and an edit does not restart it.
    std::fs::write(package.join("main.luau"), "-- one").unwrap();
    std::fs::write(package.join("wheel-plugin.toml"), plugin_manifest("demo")).unwrap();
    next_push(&mut ws, &styled, "-- one").await;
    while tokio::time::timeout(Duration::from_secs(3), recv(&mut ws)).await.is_ok() {}
    std::fs::write(&file, "body { color: teal }").unwrap();
    assert_eq!(reloads(&mut ws).await, [artifact], "after the page became a script");
    common::remove(&dir);
}

/// `pane_render` pictures a web pane, a plugin's page and a browser pane with no client, in
/// wheeld's own headless browser, inside the part of a phone's screen the system leaves a page.
/// A machine with no Chromium says so and passes.
#[tokio::test(flavor = "multi_thread")]
async fn pane_render_pictures_web_plugin_and_browser_panes_with_no_client() {
    let (dir, package) = page_plugin("render", &page_manifest(""));
    // Without the viewport tag a phone lays the page out 980 points wide.
    // Its script is written in the page, which the file has to opt into (ADR-0084).
    let red = "<meta name=\"wheel-scripts\" content=\"any\"><meta name=viewport content='width=device-width'><body style='margin:0;background:#000'><canvas id=c width=100 height=100></canvas><script>const g=c.getContext('webgl2');g.clearColor(1,0,0,1);g.clear(g.COLOR_BUFFER_BIT)</script>";
    std::fs::write(package.join("web/index.html"), red).unwrap();
    std::fs::create_dir_all(dir.join("a/site")).unwrap();
    std::fs::write(dir.join("a/site/index.html"), red.replace("1,0,0,1", "0,1,0,1")).unwrap();
    register(&dir.join("a"), "site", std::path::Path::new("site"), "");
    let (mut ws, _daemon, plugin, _addr) = plugin_space_at(&dir, ("demo", "main")).await;
    let web = split(&mut ws, &plugin, Dir::Right).await;
    let site = ClientMsg::PaneSetKind { files: None, home: None, req: Some(10), pane: web.clone(), kind: NewPaneKind::Web, artifact: Some("site".into()), scope: None, url: None, plugin: None };
    ok(&mut ws, site).await;
    let browser = split(&mut ws, &web, Dir::Right).await;
    let blank = ClientMsg::PaneSetKind { files: None, home: None, req: Some(11), pane: browser.clone(), kind: NewPaneKind::Browser, artifact: None, scope: None, url: Some("about:blank".into()), plugin: None };
    ok(&mut ws, blank).await;

    let render = |pane: &str, profile: &str, scale: f32| serde_json::to_value(ClientMsg::PaneRender { req: Some(80), pane: pane.into(), width: None, height: None, scale: Some(scale), profile: Some(profile.into()), wait: None }).unwrap();
    // No ceiling on these replies: wheeld ends every render itself and answers, and a web render's
    // deadline plus its browser's start and end is longer than [`common::HANG`].
    for (pane, colour) in [(&plugin, [255, 0, 0, 255]), (&web, [0, 255, 0, 255])] {
        for (profile, size, top) in [("phone", (390, 844), 47), ("desktop", (1440, 900), 0)] {
            match call_json_within(&mut ws, render(pane, profile, 1.), None).await {
                ServerMsg::PaneRendered { path, width, height, .. } => {
                    assert_eq!((width, height), size);
                    let picture = image::open(&path).unwrap().into_rgba8();
                    assert_eq!(picture.get_pixel(50, top + 50).0, colour, "the canvas of {pane} at {profile}");
                }
                ServerMsg::Error { message, .. } if message.starts_with("no renderer:") => return eprintln!("skipped: {message}"),
                other => panic!("{other:?}"),
            }
        }
    }
    // The browser's pass ends with its render and leaves no profile behind.
    assert_eq!(std::fs::read_dir(dir.join("inst/render-browsers")).unwrap().count(), 0);
    // A page that draws one flat colour is an error, never a blank picture.
    let refused = call_json_within(&mut ws, render(&browser, "desktop", 0.5), None).await;
    assert!(matches!(&refused, ServerMsg::Error { message, .. } if message.contains("drew nothing but the colour")), "{refused:?}");
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_backends_page_is_proxied_behind_the_token() {
    let (dir, _package) = page_plugin("proxy", &page_manifest("actions = [\"demo.go\"]\n\n[backend]\ncommand = \"exec python3 backend.py\"\n"));
    let (mut ws, _daemon, pane, addr) = plugin_space_at(&dir, ("demo", "main")).await;
    let at = |path: &str| format!("/artifacts/{pane}/{path}");
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");

    // The layout says the pane is a page, and no script is served for it.
    let (spaces, _) = layout(&mut ws).await;
    assert!(matches!(find_kind(&spaces[0].root, &pane), Some(PaneKind::Plugin { page: Some(page), .. }) if page == "web/index.html"));
    let refused = call(&mut ws, ClientMsg::PluginSource { req: Some(70), pane: pane.clone() }).await;
    assert!(matches!(&refused, ServerMsg::Error { message, .. } if message.contains("web page")), "{refused:?}");

    // Refused without the token, with a wrong one, and from another site's page; the backend is not even started.
    assert_eq!(http_get(&addr, &at("web/index.html"), "").await.0, 401);
    assert_eq!(http_get(&addr, &at("web/index.html"), "Authorization: Bearer wrong\r\n").await.0, 401);
    assert_eq!(http_get(&addr, &at("web/index.html"), &format!("{bearer}Origin: https://evil.test\r\n")).await.0, 403);
    assert_eq!(http_send("POST", &addr, &at("save"), "", "x").await.0, 401);
    let listed = call(&mut ws, ClientMsg::PluginLs { req: Some(71), space: None, pane: Some(pane.clone()), dir: None }).await;
    let ServerMsg::Plugins { plugins, .. } = listed else { panic!("{listed:?}") };
    assert_eq!(plugins[0].backend.as_ref().unwrap().port, None, "a refused request started the backend");

    // The pane's own address leads to the manifest's page, which the backend answers.
    let (status, response) = http_get(&addr, &at("?x=1"), &bearer).await;
    assert_eq!(status, 307, "{response}");
    assert!(response.contains(&format!("location: {}?x=1", at("web/index.html"))), "{response}");
    let (status, response) = http_get(&addr, &at("web/index.html"), &bearer).await;
    assert_eq!(status, 200, "{response}");
    assert!(response.contains("<p>pid "), "{response}");
    assert!(response.contains("cache-control: no-cache\r\n"), "a page's file would be shown again after a reload: {response}");
    let (_, response) = http_send("POST", &addr, &at("save"), &bearer, "hello").await;
    assert!(response.ends_with("posted hello"), "{response}");
    read_events(&addr, &at("feed"), &bearer, "data: first").await;

    // The backend sees which pane asks, whatever the page claims, and never the token.
    let forged = format!("{bearer}Cookie: wheel_token={TOKEN}; mine=1\r\nWheel-Pane: p999\r\nWheel-Key: guess\r\nWheel-Dir: /etc\r\n");
    let (_, response) = http_get(&addr, &at("headers?a=1"), &forged).await;
    let seen: serde_json::Value = serde_json::from_str(response.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert!(!response.contains(TOKEN), "{response}");
    assert_eq!(seen["headers"]["wheel-pane"], pane.as_str());
    assert!(seen["headers"]["wheel-dir"].as_str().unwrap().ends_with("/a"), "{seen}");
    std::fs::create_dir_all(dir.join("a/sub")).unwrap();
    ok(&mut ws, ClientMsg::PaneChangeDir { req: Some(73), pane: pane.clone(), dir: dir.join("a/sub").to_string_lossy().into_owned(), force: false }).await;
    let (_, response) = http_get(&addr, &at("headers?token=mine&a=2"), &bearer).await;
    let below: serde_json::Value = serde_json::from_str(response.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert!(below["headers"]["wheel-dir"].as_str().unwrap().ends_with("/a/sub"), "{below}");
    assert_eq!(below["headers"]["wheel-project"], seen["headers"]["wheel-project"]);
    assert!(below["headers"]["wheel-project"].as_str().unwrap().ends_with("/a"), "{below}");
    // `token` is the page's own once wheeld's came another way.
    assert_eq!(below["path"], "/headers?token=mine&a=2");

    // A client token in the URL never reaches the backend or stays in the page's address, whatever
    // came with it, and lets the request in whatever the cookie says.
    let cookie = format!("Cookie: wheel_token={TOKEN}\r\n");
    let escaped = format!("%{:02x}{}", TOKEN.as_bytes()[0], &TOKEN[1..]);
    for with in ["", &cookie, &bearer, "Cookie: wheel_token=stale\r\n"] {
        for query in [format!("token={TOKEN}"), format!("token={TOKEN}&token=mine"), format!("token=mine&token={TOKEN}"), format!("%74oken={escaped}")] {
            for path in ["", "headers"] {
                let (status, response) = http_get(&addr, &at(&format!("{path}?{query}")), with).await;
                assert_eq!(status, 303, "{with:?} {path}?{query}: {response}");
                assert!(response.contains(&format!("location: {}\r\n", at(path))), "{response}");
                // The cookie holds the page's own token, never the one in the URL.
                assert!(response.contains(&format!("set-cookie: wheel_token=page~-~{pane}~")), "{response}");
                assert!(!response.contains(TOKEN), "{response}");
            }
        }
    }
    // One that is no client token lets nobody in.
    for with in ["", "Cookie: wheel_token=stale\r\n"] {
        assert_eq!(http_get(&addr, &at("headers?token=mine"), with).await.0, 401, "{with:?}");
    }
    let (_, response) = http_get(&addr, &at("headers?token=mine"), &cookie).await;
    assert!(response.contains("/headers?token=mine"), "{response}");
    // What only an artifact's entry allows is refused to a plugin's page.
    for (to, body) in [("submit", r#"{"a":1}"#), ("run", r#"{"command":"true","cwd":"/tmp"}"#), ("review-flag", r#"{"id":"a","verdict":"good"}"#)] {
        let (status, response) = http_send("POST", &addr, &at(&format!(".wheel/{to}")), &bearer, body).await;
        assert!(matches!(status, 400 | 403), "{to}: {response}");
    }
    assert_eq!(seen["headers"]["cookie"], "mine=1");
    assert_eq!((seen["path"].as_str(), seen["keyed"].as_bool()), (Some("/headers?a=1"), Some(true)));

    // `.wheel/` stays wheeld's.
    assert_eq!(http_get(&addr, &at(".wheel/wheel.css"), &bearer).await.0, 200);
    assert_eq!(http_get(&addr, &at(".wheel/nothing"), &bearer).await.0, 404);

    // An action still goes to the same backend over JSON-RPC.
    let act = ClientMsg::PluginAction { req: Some(72), pane: pane.clone(), action: "demo.go".into(), args: serde_json::json!({"n": 1}) };
    match call(&mut ws, act).await {
        ServerMsg::PluginAction { result, .. } => assert_eq!(result, serde_json::json!({"went": {"n": 1}})),
        other => panic!("{other:?}"),
    }
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_page_loads_again_when_its_backend_does_and_says_why_it_cannot() {
    let (dir, package) = page_plugin("restart", &page_manifest("\n[backend]\ncommand = \"exec python3 backend.py\"\n"));
    let (mut ws, _daemon, pane, addr) = plugin_space_at(&dir, ("demo", "main")).await;
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let at = |path: &str| format!("/artifacts/{pane}/{path}");
    let (_, first) = http_get(&addr, &at("web/index.html"), &bearer).await;

    assert_eq!(http_get(&addr, &at("crash"), &bearer).await.0, 502);
    let (status, body) = loop {
        let answer = http_get(&addr, &at("web/index.html"), &bearer).await;
        if answer.1.contains("exited with status 3") {
            break answer;
        }
    };
    assert_eq!(status, 502, "{body}");
    assert!(reloads_within(&mut ws, &pane, common::HANG).await, "no reload when the backend ran again");
    let (status, second) = http_get(&addr, &at("web/index.html"), &bearer).await;
    assert_eq!(status, 200);
    assert_ne!(first.split("\r\n\r\n").nth(1), second.split("\r\n\r\n").nth(1), "the same process answered");

    // A backend that answers `initialize` and never listens is named, with the port.
    std::fs::write(package.join("backend.py"), PAGE_BACKEND.replace("threading.Thread(target=server.serve_forever, daemon=True).start()", "server.server_close()")).unwrap();
    assert_eq!(http_get(&addr, &at("crash"), &bearer).await.0, 502);
    assert!(reloads_within(&mut ws, &pane, common::HANG).await);
    let (status, body) = http_get(&addr, &at("web/index.html"), &bearer).await;
    assert_eq!(status, 502);
    assert!(body.contains("nothing listens on 127.0.0.1:"), "{body}");

    // A pane whose package is gone still answers with the reason.
    std::fs::remove_dir_all(&package).unwrap();
    let (status, body) = http_get(&addr, &at("web/index.html"), &bearer).await;
    assert_eq!(status, 404);
    assert!(body.contains("no plugin demo"), "{body}");
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watched_file_reloads_a_plugin_page_and_restarts_nothing() {
    let (dir, package) = page_plugin("watch", &page_manifest("watch = [\"web/*\"]\n\n[backend]\ncommand = \"exec python3 backend.py\"\n"));
    let (mut ws, _daemon, pane, addr) = plugin_space_at(&dir, ("demo", "main")).await;
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let page = format!("/artifacts/{pane}/web/index.html");
    let body = |answer: (u16, String)| answer.1.split("\r\n\r\n").nth(1).unwrap().to_string();
    let first = body(http_get(&addr, &page, &bearer).await);
    std::fs::write(package.join("web/style.css"), "p { color: red }").unwrap();
    assert!(reloads_within(&mut ws, &pane, common::HANG).await, "a watched file changed and nothing reloaded");
    assert_eq!(body(http_get(&addr, &page, &bearer).await), first, "the backend restarted");
    std::fs::write(package.join("notes.txt"), "x").unwrap();
    assert!(!reloads_within(&mut ws, &pane, Duration::from_millis(1500)).await, "a file outside the watch reloaded the page");
    common::remove(&dir);
}

/// A page is as old as its backend's files: a change to one reloads the page while the backend has
/// yet to run, and once it runs again after a change, with a page it never answered among them.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_to_a_backends_files_reloads_its_pages_whether_or_not_it_runs() {
    let (dir, package) = page_plugin("backend-files", &page_manifest("\n[backend]\ncommand = \"exec python3 backend.py\"\nwatch = [\"rows.txt\"]\n"));
    std::fs::write(package.join("rows.txt"), "one").unwrap();
    let (mut ws, _daemon, asked, addr) = plugin_space_at(&dir, ("demo", "main")).await;
    let kept = split(&mut ws, &asked, Dir::Right).await;
    ok(&mut ws, set_plugin(&kept, Some(("demo", "main")))).await;
    // The files just written can reload a pane once: let that pass.
    while tokio::time::timeout(Duration::from_secs(3), recv(&mut ws)).await.is_ok() {}

    std::fs::write(package.join("rows.txt"), "two").unwrap();
    assert_eq!(reloads(&mut ws).await.into_iter().collect::<std::collections::BTreeSet<_>>(), [asked.clone(), kept.clone()].into());

    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    assert_eq!(http_get(&addr, &format!("/artifacts/{asked}/web/index.html"), &bearer).await.0, 200);
    assert!(!reloads_within(&mut ws, &kept, Duration::from_millis(1500)).await, "a backend that came up over unchanged files reloaded a page");
    std::fs::write(package.join("rows.txt"), "three").unwrap();
    let mut stale = std::collections::BTreeSet::from([asked, kept]);
    while !stale.is_empty() {
        let message = tokio::time::timeout(common::HANG, recv(&mut ws)).await.unwrap_or_else(|_| panic!("never reloaded: {stale:?}"));
        if let ServerMsg::PaneReload { pane, .. } = message {
            stale.remove(&pane);
        }
    }
    common::remove(&dir);
}

/// `[commands]` run in a process of Wheel's own, which serves no page.
#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_with_commands_and_no_backend_is_served_from_its_folder() {
    let (dir, _package) = page_plugin("commands", &page_manifest("\n[commands.feeds.now]\nrun = \"date +%s\"\nevery = 60\n"));
    let (_ws, _daemon, pane, addr) = plugin_space_at(&dir, ("demo", "main")).await;
    let (status, response) = http_get(&addr, &format!("/artifacts/{pane}/web/index.html"), &format!("Authorization: Bearer {TOKEN}\r\n")).await;
    assert!(status == 200 && response.contains("from the folder"), "{response}");
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_with_pages_and_no_backend_is_served_from_its_folder() {
    let (dir, package) = page_plugin("folder", &page_manifest(""));
    std::fs::write(package.join(".secret"), "x").unwrap();
    std::fs::write(dir.join("outside.txt"), "x").unwrap();
    std::os::unix::fs::symlink(dir.join("outside.txt"), package.join("web/link.txt")).unwrap();
    let (mut ws, _daemon, pane, addr) = plugin_space_at(&dir, ("demo", "main")).await;
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let at = |path: &str| format!("/artifacts/{pane}/{path}");
    let (status, response) = http_get(&addr, &at("web/index.html"), &bearer).await;
    assert_eq!(status, 200, "{response}");
    assert!(response.contains("from the folder") && response.contains("text/html"), "{response}");
    assert_eq!(http_get(&addr, &at("web/index.html"), "").await.0, 401);
    for hidden in [".secret", "web/link.txt", "web/../../../wheel.toml", "nothing.html"] {
        assert_eq!(http_get(&addr, &at(hidden), &bearer).await.0, 404, "{hidden}");
    }
    assert_eq!(http_send("POST", &addr, &at("web/index.html"), &bearer, "x").await.0, 405);
    std::fs::write(package.join("web/index.html"), "<p>edited</p>").unwrap();
    assert!(reloads_within(&mut ws, &pane, common::HANG).await, "a saved page did not reload");

    // Built files below the page reload it too.
    std::fs::create_dir_all(package.join("web/dist")).unwrap();
    std::fs::write(package.join("web/dist/app.js"), "1").unwrap();
    assert!(reloads_within(&mut ws, &pane, common::HANG).await, "a rebuilt dist did not reload");

    // A folder without its slash goes to the address its own relative links resolve from.
    std::fs::create_dir_all(package.join("web/docs")).unwrap();
    std::fs::write(package.join("web/docs/index.html"), "docs").unwrap();
    let (status, response) = http_get(&addr, &at("web/docs"), &bearer).await;
    assert!(status == 308 && response.contains(&format!("location: {}\r\n", at("web/docs/"))), "{response}");
    assert_eq!(http_get(&addr, &at("web/docs/"), &bearer).await.0, 200);

    // links.js opens a file of the page's folder in a pane beside it.
    std::fs::write(package.join("web/notes.txt"), "x").unwrap();
    let (status, response) = http_send("POST", &addr, &at(".wheel/open"), &bearer, r#"{"path":"web/notes.txt"}"#).await;
    assert_eq!(status, 200, "{response}");

    // The page's own values outlive a restart of wheeld, as a web pane's do.
    let (status, _) = http_put(&addr, &at(".wheel/state/pick"), &bearer, "1").await;
    assert_eq!(status, 204);
    let kept = dir.join("inst/panes").join(&pane);
    assert!(kept.is_dir());
    let (_url, again) = start_daemon_logging(Some(dir.join("inst/spaces.json")), dir.join("inst/again.log").to_string_lossy().into_owned()).await;
    assert!(kept.is_dir(), "the restore deleted the page's values");
    drop(again);

    // The manifest turns the pane into a script pane: the layout says so and the script is served.
    std::fs::write(package.join("main.luau"), "-- one").unwrap();
    std::fs::write(package.join("wheel-plugin.toml"), plugin_manifest("demo")).unwrap();
    next_push(&mut ws, &pane, "-- one").await;
    let (spaces, _) = layout(&mut ws).await;
    assert!(matches!(find_kind(&spaces[0].root, &pane), Some(PaneKind::Plugin { page: None, .. })));
    common::remove(&dir);
}

/// Live video is a response that never ends: each chunk reaches the client before the backend
/// sends the next, and the backend's response is closed when the client leaves.
#[tokio::test(flavor = "multi_thread")]
async fn a_response_that_never_ends_streams_through_a_plugin_page() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (dir, _package) = page_plugin("endless", &page_manifest("\n[backend]\ncommand = \"exec python3 backend.py\"\n"));
    let (_ws, _daemon, pane, addr) = plugin_space_at(&dir, ("demo", "main")).await;
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let at = |path: &str| format!("/artifacts/{pane}/{path}");
    let mut video = tokio::net::TcpStream::connect(&addr).await.unwrap();
    video.write_all(format!("GET {} HTTP/1.1\r\nHost: {addr}\r\n{bearer}\r\n", at("video")).as_bytes()).await.unwrap();
    let mut read = Vec::new();
    for n in 0..20u8 {
        // Every byte of chunk `n` arrives while the backend waits to be told so.
        let whole = tokio::time::timeout(common::HANG, async {
            while read.iter().filter(|b| **b == n).count() < 20000 {
                let mut some = [0; 16384];
                let count = video.read(&mut some).await.unwrap();
                assert_ne!(count, 0, "the response ended");
                read.extend_from_slice(&some[..count]);
            }
        });
        assert!(whole.await.is_ok(), "chunk {n} was held back; {} bytes so far", read.len());
        read.clear();
        assert_eq!(http_get(&addr, &at("got"), &bearer).await.0, 200);
    }
    drop(video);
    let (_, response) = http_get(&addr, &at("left"), &bearer).await;
    assert!(response.ends_with("left True"), "{response}");
    common::remove(&dir);
}

/// wheeld starts neither an external backend nor one it attaches to, so it has no port of theirs:
/// their pages say so, and nothing of the package is served in their place.
#[tokio::test(flavor = "multi_thread")]
async fn a_backend_wheeld_does_not_start_serves_no_page() {
    let (dir, _package) = page_plugin("external", &page_manifest("\n[backend]\ncommand = \"exec python3 backend.py\"\n"));
    std::fs::write(dir.join("a/wheel.toml"), format!("[[external_backend]]\nid = \"demo\"\nconnect = \"unix://{}\"\n", dir.join("none.sock").display())).unwrap();
    let (_ws, _daemon, pane, addr) = plugin_space_at(&dir, ("demo", "main")).await;
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let (status, response) = http_get(&addr, &format!("/artifacts/{pane}/web/index.html"), &bearer).await;
    assert_eq!(status, 502, "{response}");
    assert!(response.contains("[[external_backend]]") && !response.contains("from the folder"), "{response}");
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_request_inside_the_debounce_does_not_stop_the_push() {
    let dir = std::env::temp_dir().join(format!("wheel-plugin-debounce-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let package = dir.join("a/.wheel/plugins/demo");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("wheel-plugin.toml"), plugin_manifest("demo")).unwrap();
    std::fs::write(package.join("main.luau"), "-- one").unwrap();
    let (mut ws, _daemon, pane) = plugin_space(&dir, ("demo", "main")).await;

    // A client asks for the source right after the save, before the watch has read it.
    std::fs::write(package.join("main.luau"), "-- two").unwrap();
    // Every client gets the save, whoever asked in between.
    let reply = reply_and_push(
        &mut ws,
        ClientMsg::PluginSource { req: Some(60), pane: pane.clone() },
        60,
        &pane,
        "-- two",
    )
    .await;
    assert!(reply == "-- one" || reply == "-- two");
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_save_reaches_clients_while_another_file_in_the_package_keeps_changing() {
    let dir = std::env::temp_dir().join(format!("wheel-plugin-churn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let package = dir.join("a/.wheel/plugins/demo");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("wheel-plugin.toml"), plugin_manifest("demo")).unwrap();
    std::fs::write(package.join("main.luau"), "-- one").unwrap();
    let (mut ws, _daemon, pane) = plugin_space(&dir, ("demo", "main")).await;

    // A backend writes its log under the package faster than the folder can go quiet.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let churn = {
        let (stop, log) = (stop.clone(), package.join("backend.log"));
        std::thread::spawn(move || {
            let mut n = 0u64;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                n += 1;
                std::fs::write(&log, n.to_string()).unwrap();
                std::thread::sleep(Duration::from_millis(2));
            }
        })
    };
    std::fs::write(package.join("main.luau"), "-- two").unwrap();
    // The save is read though the folder never goes quiet.
    next_push(&mut ws, &pane, "-- two").await;
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    churn.join().unwrap();
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_save_in_a_symlinked_package_reaches_clients() {
    let dir = std::env::temp_dir().join(format!("wheel-plugin-linked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // The package lives in a repo; the plugins folder holds only a link to it.
    let repo = dir.join("repo/demo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("wheel-plugin.toml"), plugin_manifest("demo")).unwrap();
    std::fs::write(repo.join("main.luau"), "-- one").unwrap();
    std::fs::create_dir_all(dir.join("a/.wheel/plugins")).unwrap();
    std::os::unix::fs::symlink(&repo, dir.join("a/.wheel/plugins/demo")).unwrap();
    let (mut ws, _daemon, pane) = plugin_space(&dir, ("demo", "main")).await;

    std::fs::write(repo.join("main.luau"), "-- two").unwrap();
    // The watch's first read can carry the first save without any event; the second needs one.
    next_push(&mut ws, &pane, "-- two").await;
    std::fs::write(repo.join("main.luau"), "-- three").unwrap();
    next_push(&mut ws, &pane, "-- three").await;
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_folder_made_after_the_pane_opened_is_watched() {
    let dir = std::env::temp_dir().join(format!("wheel-plugin-late-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // The built-in sample is all there is: the project has no `.wheel` folder yet.
    let (mut ws, _daemon, pane) = plugin_space(&dir, ("sample", "counter")).await;
    let plugins = dir.join("a/.wheel/plugins");
    let manifest = "[plugin]\nid = \"sample\"\nversion = \"2.0.0\"\n\n[[pane]]\nid = \"counter\"\ntitle = \"Counter\"\nscript = \"main.luau\"\n";
    let make = |text: &str| {
        std::fs::create_dir_all(plugins.join("sample")).unwrap();
        std::fs::write(plugins.join("sample/wheel-plugin.toml"), manifest).unwrap();
        std::fs::write(plugins.join("sample/main.luau"), text).unwrap();
    };
    make("-- project one");
    next_push(&mut ws, &pane, "-- project one").await;
    // The folder goes (the built-in shows again) and comes back: the new folder is watched too.
    std::fs::remove_dir_all(dir.join("a/.wheel")).unwrap();
    // The built-in script is back.
    next_push(&mut ws, &pane, "update").await;
    make("-- project two");
    next_push(&mut ws, &pane, "-- project two").await;
    std::fs::write(plugins.join("sample/main.luau"), "-- project three").unwrap();
    next_push(&mut ws, &pane, "-- project three").await;
    common::remove(&dir);
}

/// What `plugin_embed` answered: the page id and the scope the name resolved in, or the error.
async fn embed(ws: &mut Ws, pane: &str, artifact: &str) -> Result<(String, wheel_proto::ArtifactScope), String> {
    match call(ws, ClientMsg::PluginEmbed { req: Some(60), pane: pane.into(), artifact: artifact.into() }).await {
        ServerMsg::PluginEmbed { id, scope, .. } => Ok((id, scope)),
        ServerMsg::Error { message, .. } => Err(message),
        other => panic!("expected plugin_embed, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_pane_embeds_an_artifact_served_as_a_web_panes_page() {
    let dir = std::env::temp_dir().join(format!("wheel-embed-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let site = dir.join("site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.html"), "<p>embedded</p>").unwrap();
    register(&dir, "site", std::path::Path::new("site"), "");
    let inst = dir.join("inst");
    std::fs::create_dir_all(&inst).unwrap();
    let (url, _daemon) = start_daemon(Some(inst.join("spaces.json"))).await;
    let addr = url.trim_start_matches("ws://").split('/').next().unwrap().to_string();
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&dir.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);

    // Only a pane that shows a plugin embeds.
    let refused = embed(&mut ws, &pane, "site").await.unwrap_err();
    assert!(refused.contains("is not a plugin pane"), "{refused}");
    assert_eq!(embed(&mut ws, "p999999", "site").await.unwrap_err(), "no pane p999999");

    ok(&mut ws, set_plugin(&pane, Some(("sample", "counter")))).await;
    // A name the space cannot resolve, or that is no plain name, is refused.
    for bad in ["nosuch", "../site", ""] {
        assert!(embed(&mut ws, &pane, bad).await.is_err(), "{bad:?} resolved");
    }
    let (id, scope) = embed(&mut ws, &pane, "site").await.unwrap();
    assert_eq!(scope, wheel_proto::ArtifactScope::Project);
    assert_eq!(embed(&mut ws, &pane, "site").await.unwrap().0, id, "the same artifact gets the same page");
    let (status, body) = http_get(&addr, &format!("/artifacts/{id}/"), &bearer).await;
    assert_eq!(status, 200);
    assert!(body.ends_with("<p>embedded</p>"), "{body}");
    for asset in ["wheel.css", "lightbox.js", "links.js", "prompt.js", "client.js", "app.js", "stream.js"] {
        let (status, _) = http_get(&addr, &format!("/artifacts/{id}/.wheel/{asset}"), &bearer).await;
        assert_eq!(status, 200, ".wheel/{asset}");
    }
    // A file link in the embedded page opens beside the plugin pane that embeds it.
    std::fs::write(site.join("notes.txt"), "notes").unwrap();
    let body = serde_json::json!({ "path": "notes.txt" }).to_string();
    let (status, reply) = http_send("POST", &addr, &format!("/artifacts/{id}/.wheel/open"), &bearer, &body).await;
    assert_eq!(status, 200, "{reply}");
    let reply: serde_json::Value = serde_json::from_str(reply.rsplit("\r\n\r\n").next().unwrap()).unwrap();
    let (spaces, _) = layout(&mut ws).await;
    let space = spaces.iter().find(|s| kind_of(s, &pane).is_some()).unwrap();
    assert!(browser_url(space, reply["pane"].as_str().unwrap()).ends_with("/notes.txt"));
    // Watched as a web pane's page: a change reloads it under its id.
    std::fs::write(site.join("index.html"), "<p>changed</p>").unwrap();
    let reloaded = tokio::time::timeout(common::HANG, async {
        loop {
            if let ServerMsg::PaneReload { pane, .. } = recv(&mut ws).await {
                if pane == id {
                    break;
                }
            }
        }
    })
    .await;
    assert!(reloaded.is_ok(), "no pane_reload for embed page {id}");

    // A plugin pane keeps the 16 pages it asked for last; the 17th ends the least recent.
    for n in 0..16 {
        register(&dir, &format!("site{n}"), std::path::Path::new("site"), "");
    }
    let mut last = String::new();
    for n in 0..16 {
        last = embed(&mut ws, &pane, &format!("site{n}")).await.unwrap().0;
    }
    let (status, _) = http_get(&addr, &format!("/artifacts/{id}/"), &bearer).await;
    assert_eq!(status, 404, "the 17th embed ends the least recently used page");
    let (status, _) = http_get(&addr, &format!("/artifacts/{last}/"), &bearer).await;
    assert_eq!(status, 200);
    let id = last;

    // The page ends with the plugin pane's content.
    ok(
        &mut ws,
        ClientMsg::PaneSetKind { files: None, home: None, req: Some(61), pane: pane.clone(), kind: NewPaneKind::Terminal, artifact: None, scope: None, url: None, plugin: None },
    )
    .await;
    let (status, _) = http_get(&addr, &format!("/artifacts/{id}/"), &bearer).await;
    assert_eq!(status, 404, "the embed page outlived its plugin pane");
    common::remove(&dir);
}

/// A browser pane with a home, and the pane id, in a fresh daemon.
async fn browser_pane_for_where(name: &str) -> (String, Ws, common::Daemon, std::path::PathBuf, String) {
    let base = std::env::temp_dir().join(format!("wheel-where-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let project = base.join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let (url, serving) = start_daemon(Some(base.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&project.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(30),
            pane: pane.clone(),
            kind: NewPaneKind::Browser,
            artifact: None,
            scope: None,
            url: Some("https://home.example/".into()),
            plugin: None,
        },
    )
    .await;
    (url, ws, serving, base, pane)
}

async fn info_fields(ws: &mut Ws, pane: &str) -> Vec<(String, String)> {
    match call(
        ws,
        ClientMsg::PaneInfo {
            req: Some(77),
            pane: pane.into(),
        },
    )
    .await
    {
        ServerMsg::PaneInfo { fields, .. } => fields.into_iter().map(|f| (f.label, f.value)).collect(),
        other => panic!("expected pane_info, got {other:?}"),
    }
}

fn field_of<'a>(fields: &'a [(String, String)], label: &str) -> Option<&'a str> {
    fields.iter().find(|(l, _)| l == label).map(|(_, v)| v.as_str())
}

/// `where`: a Mac client that answers it shows in `pane_info` beside the home, and `pane_inspect`
/// returns its page and title; with no Mac client the field reads "not attached" at once.
#[tokio::test(flavor = "multi_thread")]
async fn pane_info_asks_the_mac_browser_where_it_is() {
    let (url, mut ws, _keep, base, pane) = browser_pane_for_where("mac").await;

    // No Mac client: nothing is asked, so the field does not read "no answer".
    let fields = info_fields(&mut ws, &pane).await;
    assert_eq!(field_of(&fields, "Home"), Some("https://home.example/"));
    assert_eq!(field_of(&fields, "Mac"), Some("not attached"));
    assert!(fields.iter().all(|(l, _)| !l.starts_with("Phone")), "{fields:?}");

    let mut renderer = connect(&url).await;
    renderer
        .send(Message::Text(serde_json::to_string(&ClientMsg::RenderOffer { kind: wheel_proto::ClientKind::Mac }).unwrap().into()))
        .await
        .unwrap();
    let _ = layout(&mut renderer).await;
    tokio::spawn(async move {
        loop {
            let ServerMsg::InspectPane { id, action, .. } = recv(&mut renderer).await else {
                continue;
            };
            assert_eq!(action, "where");
            let answer = ClientMsg::Inspected {
                id,
                text: r#"{"url":"https://mac.example/page","title":"Mac page"}"#.into(),
            };
            renderer
                .send(Message::Text(serde_json::to_string(&answer).unwrap().into()))
                .await
                .unwrap();
        }
    });
    let fields = info_fields(&mut ws, &pane).await;
    assert_eq!(field_of(&fields, "Home"), Some("https://home.example/"));
    assert_eq!(field_of(&fields, "Mac"), Some("https://mac.example/page (Mac page)"));
    match call(
        &mut ws,
        ClientMsg::PaneInspect {
            req: Some(78),
            pane: pane.clone(),
            action: "where".into(),
            arg: None,
            path: None,
            on: None,
        },
    )
    .await
    {
        ServerMsg::Inspected { text, .. } => assert_eq!(text, "https://mac.example/page\tMac page"),
        other => panic!("expected inspected, got {other:?}"),
    }
    common::remove(&base);
}

/// A Mac client that never answers `where` makes `pane_info` return after the 3 s wait, with a
/// timeout text for that field and the home still named.
#[tokio::test(flavor = "multi_thread")]
async fn pane_info_does_not_hang_on_a_silent_browser() {
    let (url, mut ws, _keep, base, pane) = browser_pane_for_where("silent").await;
    let mut renderer = connect(&url).await;
    renderer
        .send(Message::Text(serde_json::to_string(&ClientMsg::RenderOffer { kind: wheel_proto::ClientKind::Mac }).unwrap().into()))
        .await
        .unwrap();
    let _ = layout(&mut renderer).await;
    let fields = info_fields(&mut ws, &pane).await;
    assert_eq!(field_of(&fields, "Mac"), Some("no answer within 3s"));
    assert_eq!(field_of(&fields, "Home"), Some("https://home.example/"));
    drop(renderer);
    common::remove(&base);
}

/// `pane_reload`'s `set` and `unset` on a terminal pane: the new shell has a picked value, the
/// pane saves it and a restored shell starts with it, an unset drops it, and a web pane refuses.
#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_reload_picks_env_the_pane_keeps_across_a_restart() {
    let base = std::env::temp_dir().join(format!("wheel-reload-env-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let dash = base.join(".wheel/artifacts/dash");
    std::fs::create_dir_all(&dash).unwrap();
    std::fs::write(dash.join("index.html"), "<p>dash</p>").unwrap();
    register(&base, "dash", &dash, "title = \"Dash\"\n");
    let state_file = base.join("spaces.json");
    let (url, first_daemon) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&base.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    ok(&mut ws, terminal(&pane)).await;
    let reload = |req: u64, set: &[(&str, &str)], unset: &[&str]| ClientMsg::PaneReload {
        req: Some(req),
        pane: pane.clone(),
        set: set.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        unset: unset.iter().map(|n| n.to_string()).collect(),
    };
    let echo = async |url: &str, term: &str, mark: &str| {
        common::term_type(url, TOKEN, term, format!("echo \"{mark}=[$RELOAD_PICK_TEST]\"\n").as_bytes()).await
    };
    let saved_env = |spaces: &[wheel_proto::SpaceInfo]| match find_kind(&spaces[0].root, &pane) {
        Some(PaneKind::Terminal { env, .. }) => env.clone(),
        other => panic!("not a terminal: {other:?}"),
    };

    // A name that is no variable, and a name both set and unset, are refused.
    for bad in [reload(2, &[("1X", "a")], &[]), reload(3, &[("A", "a")], &["A"])] {
        assert!(matches!(call(&mut ws, bad).await, ServerMsg::Error { .. }));
    }

    // --env: the new shell has the value, and the pane saves it.
    ok(&mut ws, reload(4, &[("RELOAD_PICK_TEST", "two words")], &[])).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(saved_env(&spaces), [("RELOAD_PICK_TEST".to_string(), "two words".to_string())].into());
    let term = term_of(&spaces[0], &pane).unwrap();
    echo(&url, &term, "picked").await;
    let text = term_text(&url, &term, "picked=[two words]").await;
    assert!(text.contains("picked=[two words]"), "{text}");

    // The pick outlives wheeld: a restored shell starts with it.
    drop(ws);
    first_daemon.abort();
    let (url, second_daemon) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(saved_env(&spaces), [("RELOAD_PICK_TEST".to_string(), "two words".to_string())].into());
    let term = term_of(&spaces[0], &pane).unwrap();
    echo(&url, &term, "restored").await;
    let text = term_text(&url, &term, "restored=[two words]").await;
    assert!(text.contains("restored=[two words]"), "{text}");

    // --unset-env drops it: the next shell does not have it, and the pane saves none.
    ok(&mut ws, reload(7, &[], &["RELOAD_PICK_TEST"])).await;
    let (spaces, _) = layout(&mut ws).await;
    assert!(saved_env(&spaces).is_empty());
    let term = term_of(&spaces[0], &pane).unwrap();
    echo(&url, &term, "dropped").await;
    let text = term_text(&url, &term, "dropped=[]").await;
    assert!(text.contains("dropped=[]"), "{text}");

    // A web pane runs no process of its own, so it refuses --env and says why.
    let web = created(
        &mut ws,
        ClientMsg::PaneSplit { req: Some(9), pane: pane.clone(), dir: Some(Dir::Right), focus: false, site: None },
    )
    .await;
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(10),
            pane: web.clone(),
            kind: NewPaneKind::Web,
            artifact: Some("dash".into()),
            scope: None,
            url: None,
            plugin: None,
        },
    )
    .await;
    let refused = call(
        &mut ws,
        ClientMsg::PaneReload { req: Some(11), pane: web.clone(), set: [("A".to_string(), "b".to_string())].into(), unset: Vec::new() },
    )
    .await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if message.contains("takes no --env") && message.contains("per artifact")),
        "{refused:?}"
    );
    drop(second_daemon);
    common::remove(&base);
}

/// `pane_reload` starts each pane again on what it is on: an empty pane stays empty, a terminal
/// gets a new shell in the directory the old one was in, a web pane is reloaded on every client
/// and runs its refresh again, and a browser pane is reloaded on every client.
#[tokio::test(flavor = "multi_thread")]
async fn a_reload_starts_each_pane_again_on_what_it_is_on() {
    let base = std::env::temp_dir().join(format!("wheel-reload-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("inner")).unwrap();
    let base = base.canonicalize().unwrap();
    let dash = base.join(".wheel/artifacts/dash");
    std::fs::create_dir_all(&dash).unwrap();
    std::fs::write(dash.join("index.html"), "<p>dash</p>").unwrap();
    register(&base, "dash", &dash, "title = \"Dash\"\ncommand = \"true\"\n");
    let (url, _) = start_daemon(Some(base.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&base.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let empty = first_pane(&spaces[0].root);
    let split = |req: u64, pane: &str| ClientMsg::PaneSplit {
        req: Some(req),
        pane: pane.into(),
        dir: Some(Dir::Right),
        focus: false,
        site: None,
    };
    let reload = |req: u64, pane: &str| ClientMsg::PaneReload {
        req: Some(req),
        pane: pane.into(),
        set: Default::default(),
        unset: Vec::new(),
    };

    // An empty pane: nothing happens, and the reload succeeds.
    ok(&mut ws, reload(10, &empty)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert!(matches!(find_kind(&spaces[0].root, &empty), Some(PaneKind::Empty { .. })));

    // A terminal: a new shell, under a new id, in the directory the old one had moved to.
    let term_pane = created(&mut ws, split(11, &empty)).await;
    ok(&mut ws, terminal(&term_pane)).await;
    let (spaces, _) = layout(&mut ws).await;
    let old = term_of(&spaces[0], &term_pane).unwrap();
    let inner = base.join("inner").to_string_lossy().to_string();
    common::term_type(&url, TOKEN, &old, format!("cd '{inner}'\n").as_bytes()).await;
    // The pane saves the directory its shell is in once the shell has taken the `cd`.
    let mut moved = false;
    for _ in common::until_hung() {
        let (spaces, _) = layout(&mut ws).await;
        if spaces[0].pane_cwd(&term_pane) == Some(inner.as_str()) {
            moved = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(moved, "the shell never moved to {inner}");
    ok(&mut ws, reload(13, &term_pane)).await;
    let (spaces, terms) = layout(&mut ws).await;
    let new = term_of(&spaces[0], &term_pane).expect("still a terminal pane");
    assert_ne!(new, old, "a new shell, under a new id");
    assert!(
        terms.iter().all(|t| t.id != old || !t.alive),
        "the old shell ended: {terms:?}"
    );
    let started = terms.iter().find(|t| t.id == new).expect("the new shell");
    assert!(started.alive, "{started:?}");
    assert_eq!(started.cwd, inner, "the new shell starts where the old one was");

    // A web pane: every client reloads it, and its refresh runs again.
    let web = created(&mut ws, split(14, &term_pane)).await;
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(15),
            pane: web.clone(),
            kind: NewPaneKind::Web,
            artifact: Some("dash".into()),
            scope: None,
            url: None,
            plugin: None,
        },
    )
    .await;
    ran(&mut ws, &web, 1).await;
    let mut other = connect(&url).await;
    ok(&mut ws, reload(16, &web)).await;
    reloaded(&mut other, &web).await;
    ran(&mut ws, &web, 2).await;

    // A browser pane: every client reloads it.
    let browser = created(&mut ws, split(17, &web)).await;
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(18),
            pane: browser.clone(),
            kind: NewPaneKind::Browser,
            artifact: None,
            scope: None,
            url: Some("https://example.com/".into()),
            plugin: None,
        },
    )
    .await;
    ok(&mut ws, reload(19, &browser)).await;
    reloaded(&mut other, &browser).await;
    common::remove(&base);
}

fn name_and_title_of(node: &Node, pane: &str) -> Option<(Option<String>, Option<String>)> {
    match node {
        Node::Pane { id, name, title, .. } => (id == pane).then(|| (name.clone(), title.clone())),
        Node::Split { a, b, .. } => name_and_title_of(a, pane).or_else(|| name_and_title_of(b, pane)),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pane_keeps_its_name_and_shows_the_title_its_program_sets() {
    let dir = std::env::temp_dir().join(format!("wheel-pane-name-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let state_file = dir.join("spaces.json");
    let (url, first_daemon) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    let rename = |name: &str| ClientMsg::PaneRename { req: Some(9), pane: pane.clone(), name: name.into() };

    ok(&mut ws, terminal(&pane)).await;
    let (spaces, _) = layout(&mut ws).await;
    let term = term_of(&spaces[0], &pane).expect("a terminal");
    // A login shell may set the title again at its next prompt, as Fedora's bash does.
    common::term_type(&url, TOKEN, &term, "unset PROMPT_COMMAND; printf '\\033]2;\\342\\234\\263 Pane names\\007'\r".as_bytes()).await;
    let mut title = None;
    for _ in common::until_hung() {
        let (spaces, _) = layout(&mut ws).await;
        title = name_and_title_of(&spaces[0].root, &pane).and_then(|(_, t)| t);
        if title.as_deref() == Some("Pane names") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(title.as_deref(), Some("Pane names"), "the title loses its spinner glyph");

    ok(&mut ws, rename("  Daemon\n work ")).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(
        name_and_title_of(&spaces[0].root, &pane),
        Some((Some("Daemon work".into()), Some("Pane names".into()))),
        "the name is one line, beside the title"
    );
    let refused = call(&mut ws, ClientMsg::PaneRename { req: Some(10), pane: "p999".into(), name: "x".into() }).await;
    assert!(matches!(refused, ServerMsg::Error { ref message, .. } if message == "no pane p999"), "{refused:?}");
    drop(ws);
    first_daemon.abort();

    let (url, _) = start_daemon(Some(state_file)).await;
    let mut ws = connect(&url).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(
        name_and_title_of(&spaces[0].root, &pane),
        Some((Some("Daemon work".into()), None)),
        "a restart keeps the name and drops the old program's title"
    );
    ok(&mut ws, terminal(&pane)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(name_and_title_of(&spaces[0].root, &pane).and_then(|(n, _)| n).as_deref(), Some("Daemon work"), "a kind change keeps the name");
    ok(&mut ws, rename("")).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_eq!(name_and_title_of(&spaces[0].root, &pane).and_then(|(n, _)| n), None, "an empty name clears it");
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mirror_of_a_web_pane_serves_its_sources_page() {
    let dir = std::env::temp_dir().join(format!("wheel-mirror-web-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let site = dir.join("site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.html"), "<p>source page</p>").unwrap();
    register(&dir, "site", std::path::Path::new("site"), "");
    let inst = dir.join("inst");
    std::fs::create_dir_all(&inst).unwrap();
    let (url, _) = start_daemon(Some(inst.join("spaces.json"))).await;
    let addr = url.trim_start_matches("ws://").split('/').next().unwrap().to_string();
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(&dir.to_string_lossy())).await;
    created(&mut ws, new_space(&dir.to_string_lossy())).await;
    let (spaces, _) = layout(&mut ws).await;
    let source = first_pane(&spaces[0].root);
    ok(
        &mut ws,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(10),
            pane: source.clone(),
            kind: NewPaneKind::Web,
            artifact: Some("site".into()),
            scope: None,
            url: None,
            plugin: None,
        },
    )
    .await;
    let mirror = match call(&mut ws, ClientMsg::PaneMirror { req: Some(11), source: source.clone(), space: spaces[1].id.clone() }).await {
        ServerMsg::Created { id, .. } => id,
        other => panic!("{other:?}"),
    };
    // The mirror's own address serves the source's page: it holds no folder or page of its own.
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let (status, response) = http_get(&addr, &format!("/artifacts/{mirror}/index.html"), &bearer).await;
    assert_eq!(status, 200, "{response}");
    assert!(response.ends_with("\r\n\r\n<p>source page</p>"), "{response}");
    common::remove(&dir);
}

fn quiet_of(spaces: &[SpaceInfo], pane: &str) -> bool {
    spaces.iter().flat_map(|s| s.trees()).any(|t| quiet_in(t, pane))
}

fn quiet_in(node: &Node, pane: &str) -> bool {
    match node {
        Node::Pane { id, quiet, .. } => id == pane && *quiet,
        Node::Split { a, b, .. } => quiet_in(a, pane) || quiet_in(b, pane),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mirror_shows_a_pane_of_another_session_and_closes_only_with_it() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let home = created(&mut ws, new_space("/tmp")).await;
    let other = created(&mut ws, ClientMsg::SessionNew { req: Some(2), name: "other".into(), dir: None }).await;
    let away = created(
        &mut ws,
        ClientMsg::SpaceCreate {
            req: Some(3),
            cwd: Some("/tmp".into()),
            name: None,
            focus: false,
                pane: None,
            session: Some(other.clone()),
        },
    )
    .await;
    let (spaces, _) = layout(&mut ws).await;
    let at = |id: &str| spaces.iter().find(|s| s.id == id).unwrap().clone();
    let source = first_pane(&at(&away).root);
    ok(&mut ws, terminal(&source)).await;

    // The source sits in another session than the space the mirror goes in.
    let mirror = created(&mut ws, ClientMsg::PaneMirror { req: Some(4), source: source.clone(), space: home.clone() }).await;
    let (spaces, _) = layout(&mut ws).await;
    let (shown, kind) = wheel_proto::shown_pane(&spaces, &mirror).unwrap();
    assert_eq!(shown, source);
    assert!(matches!(kind, PaneKind::Terminal { .. }), "{kind:?}");

    // Moving the source's space to yet another session keeps the mirror.
    let third = created(&mut ws, ClientMsg::SessionNew { req: Some(5), name: "third".into(), dir: None }).await;
    ok(&mut ws, ClientMsg::SessionMove { req: Some(6), space: away.clone(), session: third, index: None }).await;
    let (spaces, _) = layout(&mut ws).await;
    assert!(spaces.iter().any(|s| s.site_of(&mirror).is_some()), "the mirror outlives its source's move");

    // Closing the source closes the mirror.
    ok(&mut ws, ClientMsg::PaneClose { req: Some(7), pane: source.clone(), force: false }).await;
    let (spaces, _) = layout(&mut ws).await;
    assert!(spaces.iter().all(|s| s.site_of(&mirror).is_none()), "the mirror closed with its source");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quiet_pane_stays_quiet_through_a_kind_change_until_its_push_is_on() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let pane = first_pane(&spaces[0].root);
    assert!(!quiet_of(&spaces, &pane), "a pane pushes until told otherwise");
    ok(&mut ws, ClientMsg::PanePush { req: Some(2), pane: pane.clone(), on: false }).await;
    ok(&mut ws, terminal(&pane)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert!(quiet_of(&spaces, &pane), "a kind change keeps the pane quiet");
    ok(&mut ws, ClientMsg::PanePush { req: Some(3), pane: pane.clone(), on: true }).await;
    let (spaces, _) = layout(&mut ws).await;
    assert!(!quiet_of(&spaces, &pane));
    match call(&mut ws, ClientMsg::PanePush { req: Some(4), pane: "p-none".into(), on: false }).await {
        ServerMsg::Error { message, .. } => assert!(message.contains("no pane p-none"), "{message}"),
        other => panic!("expected an error, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_layout_is_moved_aside_and_wheeld_starts_empty() {
    let dir = std::env::temp_dir().join(format!("wheel-unreadable-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let state_file = dir.join("spaces.json");
    std::fs::write(&state_file, "{\"spaces\": [{\"id\": 7}]").unwrap();
    let state = wheeld::AppState::new(
        "/dev/null".into(),
        TOKEN.into(),
        dir.clone(),
        env!("CARGO_BIN_EXE_wheeld").into(),
    );
    common::restore(&state, state_file.clone()).await;
    assert!(state.spaces().spaces.is_empty());
    let aside: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.starts_with("spaces.json.unreadable-"))
        .collect();
    assert_eq!(aside.len(), 1, "{aside:?}");
    assert_eq!(
        std::fs::read_to_string(dir.join(&aside[0])).unwrap(),
        "{\"spaces\": [{\"id\": 7}]"
    );
    common::remove(&dir);
}

/// The status wheeld shows for `pane`.
fn status_of(root: &Node, pane: &str) -> Option<wheel_proto::PaneStatus> {
    match root {
        Node::Pane { id, status, .. } if id == pane => status.clone(),
        Node::Pane { .. } => None,
        Node::Split { a, b, .. } => status_of(a, pane).or_else(|| status_of(b, pane)),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn any_program_in_a_terminal_reports_its_status_in_band() {
    use base64::Engine;
    use wheel_proto::PaneStatus;
    let dir = std::env::temp_dir().join(format!("wheel-program-status-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
    let report = |body: &str| format!("printf '\\033]7501;{body}\\033\\\\'\n");
    let script = |name: &str, body: String| {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        path.display().to_string()
    };
    // A state file starts the terminal sampler, as every real wheeld has one.
    let (url, _daemon) = start_daemon(Some(dir.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let space = spaces[0].id.clone();
    let pane = first_pane(&spaces[0].root);
    ok(&mut ws, terminal(&pane)).await;
    let (spaces, _) = layout(&mut ws).await;
    let term = term_of(&spaces[0], &pane).expect("a terminal");
    let typed = async |_: &mut Ws, text: &str| common::term_type(&url, TOKEN, &term, text.as_bytes()).await;
    let view = |pane: Option<&str>| ClientMsg::View {
        req: Some(40),
        window: "w1".into(),
        session: None,
        space: Some(space.clone()),
        pane: pane.map(str::to_owned),
    };
    async fn until(ws: &mut Ws, pane: &str, want: Option<PaneStatus>, what: &str) {
        let mut seen = None;
        for _ in common::until_hung() {
            seen = status_of(&layout(ws).await.0[0].root, pane);
            if seen == want {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{what}: wanted {want:?}, the pane shows {seen:?}");
    }

    // Case 1: a program that is no coding agent says it works, then that it is idle. No client
    // shows the pane, so the finished turn reads done until one does, as a hook report's does.
    let s = script("work-idle.sh", format!("{}sleep 1\n{}sleep 30\n", report("state=working:app=build"), report("state=idle:app=build")));
    typed(&mut ws, &format!("sh {s}\r")).await;
    until(&mut ws, &pane, Some(PaneStatus::Working { progress: None, note: None, phase: None }), "working").await;
    until(&mut ws, &pane, Some(PaneStatus::Done), "idle after working, unseen").await;
    ok(&mut ws, view(Some(&pane))).await;
    until(&mut ws, &pane, Some(PaneStatus::Idle), "idle once shown").await;
    ok(&mut ws, view(None)).await;
    typed(&mut ws, "\x03").await;
    until(&mut ws, &pane, None, "the idle record ends with its program").await;

    // Case 3: working clears when its program exits, with no last report and no prompt mark.
    let s = script("work-exit.sh", format!("{}sleep 1\n", report("state=working")));
    typed(&mut ws, &format!("sh {s}\r")).await;
    until(&mut ws, &pane, Some(PaneStatus::Working { progress: None, note: None, phase: None }), "working").await;
    until(&mut ws, &pane, None, "working clears on exit").await;
    // ... and when a new shell prompt begins (OSC 133 A), the program still running.
    let s = script("work-prompt.sh", format!("{}sleep 1\nprintf '\\033]133;A\\007'\nsleep 30\n", report("state=working")));
    typed(&mut ws, &format!("sh {s}\r")).await;
    until(&mut ws, &pane, Some(PaneStatus::Working { progress: None, note: None, phase: None }), "working").await;
    until(&mut ws, &pane, None, "working clears at a prompt mark").await;
    typed(&mut ws, "\x03").await;

    // Case 4: done outlives its program and stays until a client shows the pane.
    let s = script("done.sh", report(&format!("state=done:msg={}", b64("Built 3 targets"))));
    typed(&mut ws, &format!("sh {s}\r")).await;
    until(&mut ws, &pane, Some(PaneStatus::Done), "done").await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    until(&mut ws, &pane, Some(PaneStatus::Done), "done survives its program's exit and the sampler").await;
    ok(&mut ws, view(Some(&pane))).await;
    until(&mut ws, &pane, None, "done goes once shown").await;
    ok(&mut ws, view(None)).await;

    // Blocked asks for the person, with the program's message as the reason; error stops.
    let s = script(
        "blocked.sh",
        format!("{}sleep 30\n", report(&format!("state=blocked:kind=permission:msg={}", b64("Deploy to prod?")))),
    );
    typed(&mut ws, &format!("sh {s}\r")).await;
    until(&mut ws, &pane, Some(PaneStatus::NeedsYou { waiting: 1, reason: Some("Deploy to prod?".into()) }), "blocked").await;
    typed(&mut ws, "\x03").await;
    until(&mut ws, &pane, None, "blocked clears when its program is interrupted").await;
    let s = script("error.sh", report(&format!("state=error:msg={}", b64("exit 2"))));
    typed(&mut ws, &format!("sh {s}\r")).await;
    until(&mut ws, &pane, Some(PaneStatus::Stopped { reason: Some("exit 2".into()) }), "error").await;
    ok(&mut ws, view(Some(&pane))).await;
    until(&mut ws, &pane, None, "error goes once shown").await;
    ok(&mut ws, view(None)).await;

    // Case 5: OSC 9;4 progress, read once a full reset has ended the OSC 7501 reports above.
    let s = script("progress.sh", "printf '\\033c\\033]9;4;1;40\\007'\nsleep 30\n".into());
    typed(&mut ws, &format!("sh {s}\r")).await;
    until(&mut ws, &pane, Some(PaneStatus::Working { progress: Some(40), note: None, phase: None }), "progress").await;
    typed(&mut ws, "\x03").await;
    until(&mut ws, &pane, None, "progress clears when its program is interrupted").await;
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_close_of_a_pane_a_client_reports_unsaved_edits_in_needs_force_and_the_report_ends_with_the_client() {
    let (url, _) = start_daemon(None).await;
    let mut editor = connect(&url).await;
    let mut caller = connect(&url).await;
    created(&mut editor, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut editor).await;
    let Node::Pane { id: pane, .. } = spaces[0].root.clone() else { panic!("one pane: {spaces:?}") };
    ok(&mut editor, ClientMsg::PanesDirty { req: Some(10), panes: vec![pane.clone()] }).await;
    let refused = call(&mut caller, ClientMsg::PaneClose { req: Some(11), pane: pane.clone(), force: false }).await;
    assert!(matches!(&refused, ServerMsg::Error { message, .. } if message.contains("unsaved edits")), "{refused:?}");
    ok(&mut editor, ClientMsg::PanesDirty { req: Some(12), panes: vec![] }).await;
    ok(&mut editor, ClientMsg::PanesDirty { req: Some(13), panes: vec![pane.clone()] }).await;
    drop(editor);
    // The editor's connection is gone, and its report with it.
    for _ in common::until_hung() {
        if matches!(call(&mut caller, ClientMsg::PaneClose { req: Some(14), pane: pane.clone(), force: false }).await, ServerMsg::Ok { .. }) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the pane stayed held after its reporter disconnected");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_pane_takes_the_folder_it_is_set_to_and_a_terminal_refuses_it() {
    let (url, _) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    let id = created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let space = spaces.iter().find(|s| s.id == id).unwrap();
    let Node::Pane { id: pane, .. } = space.root.clone() else { panic!("one pane: {space:?}") };

    ok(&mut ws, ClientMsg::PaneSetDir { req: Some(2), pane: pane.clone(), dir: "/usr".into() }).await;
    let (spaces, _) = layout(&mut ws).await;
    let space = spaces.iter().find(|s| s.id == id).unwrap();
    assert_eq!(space.pane_cwd(&pane), Some(resolved("/usr").as_str()));
    assert_eq!(space.name, "usr", "a space nobody renamed follows its first pane's folder");

    let refused = call(&mut ws, ClientMsg::PaneSetDir { req: Some(3), pane: pane.clone(), dir: "/no/such/folder".into() }).await;
    assert!(matches!(refused, ServerMsg::Error { .. }), "a missing folder is refused: {refused:?}");

    ok(&mut ws, terminal(&pane)).await;
    let refused = call(&mut ws, ClientMsg::PaneSetDir { req: Some(5), pane, dir: "/tmp".into() }).await;
    assert!(matches!(refused, ServerMsg::Error { .. }), "a terminal's folder is where its shell is: {refused:?}");
}

/// What `pane_exit` says about `pane`, waiting up to `wait_ms` for its process to end.
async fn exit_of(ws: &mut Ws, pane: &str, wait_ms: Option<u64>) -> wheel_proto::PaneExit {
    match call(ws, ClientMsg::PaneExit { req: Some(77), pane: pane.into(), wait_ms }).await {
        ServerMsg::PaneExit { exit, .. } => exit,
        other => panic!("pane_exit answered {other:?}"),
    }
}

/// An `exec` pane's command is its terminal's process: `pane_exit` says it runs, then how it
/// ended, a code or a signal, and says `gone` for a pane that is not there.
#[tokio::test(flavor = "multi_thread")]
async fn an_exec_pane_reports_how_its_process_ended() {
    use wheel_proto::{PaneExit, TermEnd, TermEndHow};
    let (url, _daemon) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let (spaces, _) = layout(&mut ws).await;
    let a = first_pane(&spaces[0].root);
    let run = |req: u64, command: &str| ClientMsg::PaneRun {
        req: Some(req),
        pane: a.clone(),
        command: command.into(),
        focus: false,
        site: Some(wheel_proto::PaneSite::Backgrounded),
        exec: true,
    };
    let slow = created(&mut ws, run(2, "cat")).await;
    assert_eq!(exit_of(&mut ws, &slow, None).await, PaneExit::Running);
    // A wait that times out says it still runs.
    assert_eq!(exit_of(&mut ws, &slow, Some(200)).await, PaneExit::Running);

    let failed = created(&mut ws, run(3, "echo out; exit 3")).await;
    assert_eq!(
        exit_of(&mut ws, &failed, Some(10_000)).await,
        PaneExit::Ended(TermEnd { how: TermEndHow::Exited, code: Some(3), signal: None })
    );
    let killed = created(&mut ws, run(4, "kill -TERM $$")).await;
    match exit_of(&mut ws, &killed, Some(10_000)).await {
        PaneExit::Ended(TermEnd { how: TermEndHow::Signaled, code: None, signal: Some(name) }) => {
            // `strsignal`'s name: macOS adds the number.
            assert_eq!(name, if cfg!(target_os = "macos") { "Terminated: 15" } else { "Terminated" })
        }
        other => panic!("{other:?}"),
    }
    // The end is kept with the pane, and a read after it answers at once.
    assert!(matches!(exit_of(&mut ws, &failed, None).await, PaneExit::Ended(_)));
    ok(&mut ws, ClientMsg::PaneClose { req: Some(5), pane: slow.clone(), force: true }).await;
    assert_eq!(exit_of(&mut ws, &slow, None).await, PaneExit::Gone);
    assert_eq!(exit_of(&mut ws, "p999999", None).await, PaneExit::Gone);
}

/// A restart of wheeld never runs an `exec` pane's command again: the pane comes back as a plain
/// shell and `pane_exit` says the command was lost, with no code; one that had ended keeps its code.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_never_runs_an_exec_pane_again() {
    use wheel_proto::{PaneExit, TermEnd, TermEndHow};
    let dir = std::env::temp_dir().join(format!("wheel-exec-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let state_file = dir.join("spaces.json");
    let marker = dir.join("marker");
    let (url, first_daemon) = start_daemon(Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space(dir.to_str().unwrap())).await;
    let (spaces, _) = layout(&mut ws).await;
    let a = first_pane(&spaces[0].root);
    let run = |req: u64, command: String| ClientMsg::PaneRun {
        req: Some(req),
        pane: a.clone(),
        command,
        focus: false,
        site: Some(wheel_proto::PaneSite::Backgrounded),
        exec: true,
    };
    let running = created(&mut ws, run(2, format!("echo ran >> '{}'; cat", marker.display()))).await;
    let done = created(&mut ws, run(3, "exit 5".into())).await;
    lines_when(&marker, 1).await;
    exit_of(&mut ws, &done, Some(10_000)).await;
    drop(ws);
    first_daemon.abort();

    let (url, _) = start_daemon(Some(state_file)).await;
    let mut ws = connect(&url).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(lines_when(&marker, 1).await, ["ran"]);
    assert_eq!(
        exit_of(&mut ws, &running, None).await,
        PaneExit::Ended(TermEnd { how: TermEndHow::Lost, code: None, signal: None })
    );
    assert_eq!(
        exit_of(&mut ws, &done, None).await,
        PaneExit::Ended(TermEnd { how: TermEndHow::Exited, code: Some(5), signal: None })
    );
    common::remove(&dir);
}

/// `pane_change_dir` on a terminal: a shell at its prompt is sent `cd` and kept; one running a
/// program is ended and a new shell starts in the folder.
#[tokio::test(flavor = "multi_thread")]
async fn moving_a_terminal_to_a_folder_keeps_an_idle_shell_and_restarts_a_busy_one() {
    let base = std::env::temp_dir().join(format!("wheel-pane-move-{}", std::process::id()));
    let (first, second) = (base.join("it's one"), base.join("two"));
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    let (first, second) = (resolved(&first.to_string_lossy()), resolved(&second.to_string_lossy()));
    let (url, _daemon) = start_daemon(None).await;
    let mut ws = connect(&url).await;
    created(&mut ws, new_space("/tmp")).await;
    let pane = first_pane(&layout(&mut ws).await.0[0].root);
    ok(&mut ws, terminal(&pane)).await;
    let term = term_of(&layout(&mut ws).await.0[0], &pane).unwrap();
    // The shell has started once it answers.
    common::term_type(&url, TOKEN, &term, b"echo up-$((6*7))\n").await;
    assert!(term_text(&url, &term, "up-42").await.contains("up-42"));
    let move_to = |dir: &str, force| ClientMsg::PaneChangeDir { req: Some(3), pane: pane.clone(), dir: dir.into(), force };

    // A prompt hook of the person's shell counts as running for a moment, so a refusal is asked again.
    let move_idle = |dir: String| {
        let msg = move_to(&dir, false);
        let url = url.clone();
        async move {
            let mut ws = connect(&url).await;
            for _ in common::until_hung() {
                match call(&mut ws, msg.clone()).await {
                    ServerMsg::Error { message, .. } if message.contains("is running something") => {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                    reply => return reply,
                }
            }
            panic!("the shell never went idle");
        }
    };
    let reply = move_idle(first.clone()).await;
    assert!(!matches!(reply, ServerMsg::Error { .. }), "{reply:?}");
    common::term_type(&url, TOKEN, &term, b"echo \"at:$PWD:\"\n").await;
    let mark = format!("at:{first}:");
    let text = term_text(&url, &term, &mark).await;
    assert!(text.contains(&mark), "the idle shell moved: {text}");
    assert_eq!(term_of(&layout(&mut ws).await.0[0], &pane).unwrap(), term);

    // ^U in a folder's name would clear the `cd` in the line editor and run the rest of the name.
    let hostile = base.join("x\u{15}touch pwned '");
    std::fs::create_dir_all(&hostile).unwrap();
    let reply = move_idle(hostile.to_string_lossy().into_owned()).await;
    common::term_type(&url, TOKEN, &term, b"echo after-$((6*7))\n").await;
    assert!(term_text(&url, &term, "after-42").await.contains("after-42"));
    assert!(!std::path::Path::new(&first).join("pwned").exists(), "the folder's name ran as a command: {reply:?}");
    assert!(matches!(reply, ServerMsg::Error { .. }), "{reply:?}");

    common::term_type(&url, TOKEN, &term, b"echo busy-$((6*7)); sleep 300\n").await;
    assert!(term_text(&url, &term, "busy-42").await.contains("busy-42"));
    assert!(!wait_running(&mut ws, &pane, true).await.is_empty());
    let reply = call(&mut ws, move_to(&second, false)).await;
    assert!(matches!(reply, ServerMsg::Error { .. }), "a running program is not ended unasked: {reply:?}");
    assert_eq!(term_of(&layout(&mut ws).await.0[0], &pane).unwrap(), term);
    ok(&mut ws, move_to(&second, true)).await;
    let (spaces, _) = layout(&mut ws).await;
    assert_ne!(term_of(&spaces[0], &pane).unwrap(), term, "a running program ends with its shell");
    assert_eq!(spaces[0].pane_cwd(&pane), Some(second.as_str()));
    common::remove(&base);
}

#[test]
fn a_terminal_that_cannot_be_taken_is_reported_on_the_third_descriptor() {
    let said = std::process::Command::new("/bin/sh")
        .args(["-c", r#"exec "$0" "$@" 3>&1 >/dev/null"#, env!("CARGO_BIN_EXE_wheeld-tty"), "/bin/sh", "sh"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(said.status.code(), Some(127));
    // The error number of the ioctl on /dev/null, which differs by system.
    // It says it runs with one byte before the error.
    let code: [u8; 4] = said.stdout.strip_prefix(b".").and_then(|c| c.try_into().ok()).unwrap_or_else(|| panic!("{:?} {}", said.stdout, String::from_utf8_lossy(&said.stderr)));
    assert!(i32::from_ne_bytes(code) > 0);
}
