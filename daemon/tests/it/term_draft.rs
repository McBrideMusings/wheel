//! A message held for the agent in a terminal pane goes in once the person has nothing half typed
//! there, and what they type while it goes in lands after it.

use crate::common;

use std::path::PathBuf;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use tokio_tungstenite::tungstenite::Message;
use wheel_proto::{ClientMsg, Node, PaneKind, ReportedStatus, ServerMsg};

const TOKEN: &str = "draft-test-token";
const NOTE: &str = "\x1b[200~note\x1b[201~\r";

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// A terminal pane whose `claude` writes every byte it reads to `log`.
struct Desk {
    url: String,
    ws: Ws,
    pane: String,
    term: String,
    log: PathBuf,
    _daemon: common::Daemon,
    _scratch: common::Scratch,
}

async fn connect(url: &str) -> Ws {
    tokio_tungstenite::connect_async(url).await.unwrap().0
}

async fn post(ws: &mut Ws, msg: &ClientMsg) {
    ws.send(Message::Text(serde_json::to_string(msg).unwrap().into())).await.unwrap();
}

async fn reply(ws: &mut Ws, req: u64, within: Duration) -> Option<ServerMsg> {
    let read = async {
        loop {
            let Message::Text(text) = ws.next().await.unwrap().unwrap() else { continue };
            let msg: ServerMsg = serde_json::from_str(&text).unwrap();
            if msg.req() == Some(req) {
                return msg;
            }
        }
    };
    tokio::time::timeout(within, read).await.ok()
}

impl Desk {
    async fn new(name: &str) -> Desk {
        let dir = std::env::temp_dir().join(format!("wheel-draft-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws?token={TOKEN}", listener.local_addr().unwrap());
        let state = wheeld::AppState::new("/dev/null".into(), TOKEN.into(), dir.clone(), env!("CARGO_BIN_EXE_wheeld").into());
        common::restore(&state, dir.join("spaces.json")).await;
        let daemon = common::Daemon::serve(listener, state);
        let ws = connect(&url).await;
        let log = dir.join("log");
        let mut desk = Desk { url, ws, pane: String::new(), term: String::new(), log, _daemon: daemon, _scratch: common::Scratch(dir.clone()) };
        let cwd = Some(dir.display().to_string());
        desk.call(ClientMsg::SpaceCreate { req: Some(1), cwd, name: None, focus: false, pane: None, session: None }).await;
        desk.pane = wheeld::spaces::first_pane(&desk.root().await).to_string();
        // The conversation id is how wheeld takes it for a running agent.
        let command = format!(
            "bash -c 'stty raw -echo; exec -a claude sh -c \"cat >{}; :\" claude --session-id 01a20000-0000-7000-8000-000000000001'",
            desk.log.display()
        );
        let made = desk.call(ClientMsg::PaneRun { req: Some(1), pane: desk.pane.clone(), command, focus: false, site: None, exec: false }).await;
        let ServerMsg::Created { id, .. } = made else { panic!("{made:?}") };
        desk.pane = id;
        for () in common::until_hung() {
            let root = desk.root().await;
            if let Some((term, true)) = terminal(&root, &desk.pane) {
                desk.term = term;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        desk.report(ReportedStatus::Idle).await;
        desk
    }

    async fn root(&mut self) -> Node {
        let ServerMsg::Status { spaces, .. } = self.call(ClientMsg::Status { req: Some(1) }).await else { panic!("no status") };
        spaces[0].root.clone()
    }

    async fn call(&mut self, msg: ClientMsg) -> ServerMsg {
        post(&mut self.ws, &msg).await;
        reply(&mut self.ws, 1, common::HANG).await.expect("wheeld replied")
    }

    async fn report(&mut self, status: ReportedStatus) {
        let pane = self.pane.clone();
        let said = self.call(ClientMsg::PaneReport { req: Some(1), pane, status, reason: None }).await;
        assert!(matches!(said, ServerMsg::Ok { .. }), "{said:?}");
    }

    async fn types(&self, keys: &str) {
        common::term_type(&self.url, TOKEN, &self.term, keys.as_bytes()).await;
    }

    /// A client of its own that asks for the note.
    async fn note(&self) -> Ws {
        let mut ws = connect(&self.url).await;
        post(&mut ws, &ClientMsg::AgentSendHeld { req: Some(7), agent: self.pane.clone(), text: "note".into() }).await;
        ws
    }

    async fn read(&self, want: &str) {
        let mut got = String::new();
        for () in common::until_hung() {
            got = std::fs::read_to_string(&self.log).unwrap_or_default();
            if got == want {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the agent read {got:?}, not {want:?}");
    }
}

/// `pane`'s terminal, and whether wheeld has seen an agent in it.
fn terminal(node: &Node, pane: &str) -> Option<(String, bool)> {
    match node {
        Node::Pane { id, kind: PaneKind::Terminal { term, agent, .. }, .. } if id == pane => Some((term.clone(), agent.is_some())),
        Node::Pane { .. } => None,
        Node::Split { a, b, .. } => terminal(a, pane).or_else(|| terminal(b, pane)),
    }
}

const SOON: Duration = Duration::from_millis(700);

#[tokio::test(flavor = "multi_thread")]
async fn a_note_waits_for_the_draft_to_go() {
    let desk = Desk::new("waits").await;
    // What a terminal says by itself holds nothing.
    desk.types("\x1b[I\x1b[<35;4;5M\x1b[12;40R").await;
    let mut ws = desk.note().await;
    assert!(matches!(reply(&mut ws, 7, common::HANG).await, Some(ServerMsg::AgentTyped { queued: false, .. })));
    let mut read = format!("\x1b[I\x1b[<35;4;5M\x1b[12;40R{NOTE}");
    desk.read(&read).await;

    // Sent: held until Return, then behind it.
    desk.types("he").await;
    desk.types("y").await;
    let mut ws = desk.note().await;
    assert!(reply(&mut ws, 7, SOON).await.is_none(), "held");
    read += "hey";
    desk.read(&read).await;
    desk.types("\r").await;
    assert!(matches!(reply(&mut ws, 7, common::HANG).await, Some(ServerMsg::AgentTyped { .. })));
    read += &format!("\r{NOTE}");
    desk.read(&read).await;

    // Deleted.
    desk.types("a").await;
    let mut ws = desk.note().await;
    assert!(reply(&mut ws, 7, SOON).await.is_none(), "held");
    desk.types("\x7f").await;
    assert!(matches!(reply(&mut ws, 7, common::HANG).await, Some(ServerMsg::AgentTyped { .. })));
    read += &format!("a\x7f{NOTE}");
    desk.read(&read).await;

    // Whoever asked left: nothing is typed when the draft goes.
    desk.types("b").await;
    let mut ws = desk.note().await;
    assert!(reply(&mut ws, 7, SOON).await.is_none(), "held");
    drop(ws);
    tokio::time::sleep(SOON).await;
    desk.types("\r").await;
    tokio::time::sleep(SOON).await;
    read += "b\r";
    desk.read(&read).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn keys_typed_while_a_note_goes_in_land_after_it() {
    let desk = Desk::new("behind").await;
    let mut ws = desk.note().await;
    for () in common::until_hung() {
        if std::fs::read_to_string(&desk.log).is_ok_and(|s| s.contains("note")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    desk.types("x").await;
    desk.types("y").await;
    assert!(matches!(reply(&mut ws, 7, common::HANG).await, Some(ServerMsg::AgentTyped { .. })));
    desk.read(&format!("{NOTE}xy")).await;
    let mut ws = desk.note().await;
    assert!(reply(&mut ws, 7, SOON).await.is_none(), "they are a draft");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_note_waits_while_the_agent_asks_and_fails_when_its_pane_closes() {
    let mut desk = Desk::new("asks").await;
    desk.report(ReportedStatus::NeedsYou).await;
    let mut ws = desk.note().await;
    assert!(reply(&mut ws, 7, SOON).await.is_none(), "it would answer the prompt");
    desk.report(ReportedStatus::Working).await;
    assert!(matches!(reply(&mut ws, 7, common::HANG).await, Some(ServerMsg::AgentTyped { queued: true, .. })));
    desk.read(NOTE).await;

    desk.types("half").await;
    let mut ws = desk.note().await;
    assert!(reply(&mut ws, 7, SOON).await.is_none(), "held");
    let ServerMsg::Ok { .. } = desk.call(ClientMsg::PaneClose { req: Some(1), pane: desk.pane.clone(), force: true }).await else { panic!("not closed") };
    assert!(matches!(reply(&mut ws, 7, common::HANG).await, Some(ServerMsg::Error { .. })), "no agent is left to hold it for");
}
