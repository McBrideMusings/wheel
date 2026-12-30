//! Agent panes over the socket, driven by the scripted fake agent: a turn streams back with the
//! person's own Claude configuration and Wheel's brief in place, a permission request reaches every
//! client, where the first answer resumes the agent and a second answer is refused, and a pane's
//! conversation survives a restart and moves between its chat and its terminal.

use crate::common::{self, Scratch};

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use wheel_proto::{
    ClientMsg, ConfigKind, ConfigOption, ServerMsg, AgentEvent, AgentState, StampedEvent, StartKind,
    ToolContent,
};

/// A connection to the daemon. `pending` holds the messages `client_op` read past on its way to
/// its reply; `recv` returns them before anything new off the socket.
struct Ws {
    stream: WebSocketStream<MaybeTlsStream<TcpStream>>,
    pending: std::collections::VecDeque<ServerMsg>,
}
const TOKEN: &str = "agents-test-token";

async fn start_daemon() -> String {
    start_daemon_at().await.0
}

/// The daemon's WebSocket url and its address.
async fn start_daemon_at() -> (String, std::net::SocketAddr) {
    let (url, addr, _) = start_daemon_with(env!("CARGO_BIN_EXE_wheel-fake-agent"), None).await;
    (url, addr)
}

/// A daemon whose agent panes run `command`, keeping its layout in `state_file`; the handle stops
/// it serving when aborted.
async fn start_daemon_with(
    command: &str,
    state_file: Option<std::path::PathBuf>,
) -> (String, std::net::SocketAddr, common::Daemon) {
    start_daemon_timed(command, state_file, wheeld::AgentTiming::default()).await
}

/// A daemon on `command` whose agents restart and start on `timing`'s waits.
async fn start_daemon_timed(
    command: &str,
    state_file: Option<std::path::PathBuf>,
    timing: wheeld::AgentTiming,
) -> (String, std::net::SocketAddr, common::Daemon) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    // Its instance directory is the one holding the state file, as it is in production.
    let instance = state_file
        .as_ref()
        .and_then(|p| p.parent())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| common::instance_dir("wheel-agents-instance-"));
    let state = wheeld::AppState::new(
        "/dev/null".into(),
        TOKEN.into(),
        instance.clone(),
        env!("CARGO_BIN_EXE_wheeld").into(),
    );
    // Every agent gets a home of its own, so nothing from the machine's login reaches a test.
    // A daemon restored from a state file keeps the directories, and the conversations in them.
    let claude_home = instance.join("agent-home");
    let codex_home = instance.join("codex-home");
    let pi_home = instance.join("pi-home");
    for home in [&claude_home, &codex_home, &pi_home] {
        if state_file.is_none() {
            let _ = std::fs::remove_dir_all(home);
        }
        std::fs::create_dir_all(home).unwrap();
    }
    state
        .setting_set(
            "agent.claude.home",
            claude_home.to_str().unwrap(),
            None,
            true,
        )
        .unwrap();
    state
        .setting_set("agent.codex.home", codex_home.to_str().unwrap(), None, true)
        .unwrap();
    state
        .setting_set("agent.pi.home", pi_home.to_str().unwrap(), None, true)
        .unwrap();
    // Before the layout is restored, because restoring a saved agent pane starts its agent.
    state
        .setting_set("agent.claude.command", command, None, true)
        .unwrap();
    // The same stand-in answers as Codex when a pane runs it, because Codex starts it with
    // `app-server`.
    state
        .setting_set("agent.codex.command", command, None, true)
        .unwrap();
    // And as pi, which starts it with `--mode rpc`.
    state
        .setting_set("agent.pi.command", command, None, true)
        .unwrap();
    state.set_agent_timing(timing);
    if let Some(path) = state_file {
        common::restore(&state, path).await;
    }
    let daemon = common::Daemon::serve(listener, state);
    (
        format!("ws://{addr}/ws?token={TOKEN}"),
        addr,
        daemon,
    )
}

async fn connect(url: &str) -> Ws {
    Ws {
        stream: tokio_tungstenite::connect_async(url).await.unwrap().0,
        pending: Default::default(),
    }
}

async fn send(ws: &mut Ws, msg: ClientMsg) {
    ws.stream
        .send(Message::Text(serde_json::to_string(&msg).unwrap().into()))
        .await
        .unwrap();
}

async fn recv(ws: &mut Ws) -> ServerMsg {
    if let Some(msg) = ws.pending.pop_front() {
        return msg;
    }
    recv_socket(ws).await
}

/// The next message off the socket, ignoring `pending`.
async fn recv_socket(ws: &mut Ws) -> ServerMsg {
    loop {
        let frame = tokio::time::timeout(common::HANG, ws.stream.next())
            .await
            .expect("daemon replied")
            .unwrap()
            .unwrap();
        if let Message::Text(text) = frame {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

/// Collect an agent's reply text until the turn ends.
async fn turn_text(ws: &mut Ws) -> String {
    let mut text = String::new();
    loop {
        match recv(ws).await {
            ServerMsg::Agent {
                event:
                    StampedEvent {
                        event: AgentEvent::Text { text: chunk },
                        ..
                    },
                ..
            } => text.push_str(&chunk),
            ServerMsg::Agent {
                event:
                    StampedEvent {
                        event: AgentEvent::TurnEnd { stop_reason, .. },
                        ..
                    },
                ..
            } => {
                assert_eq!(stop_reason, "end_turn");
                return text;
            }
            ServerMsg::Agent {
                event:
                    StampedEvent {
                        event: AgentEvent::Error { message, .. },
                        ..
                    },
                ..
            } => panic!("agent error: {message}"),
            _ => {}
        }
    }
}

/// Send a client op carrying `req` and return its reply: `Created`, `Ok` or `Started`. Every
/// other message read on the way, broadcasts included, waits in the connection's `pending` queue
/// for its next `recv`, so a test that goes on to wait for a broadcast the op causes still sees it.
async fn client_op(ws: &mut Ws, req: u64, msg: ClientMsg) -> ServerMsg {
    send(ws, msg).await;
    let mut skipped = Vec::new();
    let reply = loop {
        match recv_socket(ws).await {
            reply @ (ServerMsg::Created { req: r, .. }
            | ServerMsg::Ok { req: r }
            | ServerMsg::Started { req: r, .. })
                if r == req =>
            {
                break reply
            }
            ServerMsg::Error {
                req: Some(r),
                message,
                ..
            } if r == req => panic!("op {req} failed: {message}"),
            other => skipped.push(other),
        }
    };
    // Ahead of anything already queued: these arrived first.
    for msg in skipped.into_iter().rev() {
        ws.pending.push_front(msg);
    }
    reply
}

/// Make a space for `cwd`; returns its id and the one pane it holds.
async fn space(url: &str, cwd: &str) -> (String, String) {
    let mut ws = connect(url).await;
    let created = client_op(
        &mut ws,
        9001,
        ClientMsg::SpaceCreate {
            req: Some(9001),
            cwd: Some(cwd.into()),
            name: None,
            focus: true,
            pane: None,
            session: None,
        },
    )
    .await;
    let ServerMsg::Created { id, .. } = created else {
        panic!("{created:?}")
    };
    send(&mut ws, ClientMsg::Status { req: Some(9002) }).await;
    loop {
        if let ServerMsg::Status {
            req: Some(9002),
            spaces,
            ..
        } = recv(&mut ws).await
        {
            let space = spaces.into_iter().find(|s| s.id == id).unwrap();
            let pane = wheeld::spaces::first_pane(&space.root).to_string();
            return (id, pane);
        }
    }
}

/// Start an agent in `pane` with `message` as its first message; returns its agent name once it
/// is ready, or already busy with that message.
async fn start_agent(url: &str, pane: &str, message: Option<&str>) -> String {
    start_agent_as(url, pane, message, None).await
}

/// [`start_agent`] for the agent called `agent`.
async fn start_agent_as(
    url: &str,
    pane: &str,
    message: Option<&str>,
    agent: Option<&str>,
) -> String {
    let mut ws = connect(url).await;
    let started = client_op(
        &mut ws,
        9003,
        ClientMsg::PaneStart {
            req: Some(9003),
            pane: pane.into(),
            kind: StartKind::Agent,
            message: message.map(String::from),
            agent: agent.map(String::from),
            model: None,
            permission_mode: None,
            sandbox: None,
            dir: None,
        },
    )
    .await;
    match started {
        ServerMsg::Started {
            agent: Some(agent),
            state: Some(AgentState::Ready | AgentState::Busy { .. }),
            ..
        } => agent,
        other => panic!("{other:?}"),
    }
}

/// A space in `/tmp` holding one agent pane; returns the pane id and the agent name. With a
/// `message`, the agent's first turn has finished when this returns.
async fn agent_pane(url: &str, message: Option<&str>) -> (String, String) {
    let (_, pane) = space(url, "/tmp").await;
    let agent = start_agent(url, &pane, message).await;
    if message.is_some() {
        let mut ws = connect(url).await;
        transcript_when(&mut ws, &agent, |events| {
            events.contains(&AgentEvent::TurnEnd {
                turn: 1,
                stop_reason: "end_turn".into(),
            })
        })
        .await;
    }
    (pane, agent)
}

/// A new space with an agent pane whose agent is ready; returns the agent name.
async fn ready_agent(url: &str) -> String {
    agent_pane(url, None).await.1
}

/// The layout as `status` lists it, every agent pane carrying its agent's state.
async fn layout(url: &str) -> serde_json::Value {
    let mut ws = connect(url).await;
    send(&mut ws, ClientMsg::Status { req: Some(9004) }).await;
    loop {
        if let ServerMsg::Status {
            req: Some(9004),
            spaces,
            ..
        } = recv(&mut ws).await
        {
            return serde_json::json!({ "spaces": spaces });
        }
    }
}

/// Ask for an agent in `pane` and return the daemon's reply, `started` or an error, as it came.
async fn pane_start_reply(url: &str, pane: &str, message: &str) -> ServerMsg {
    let mut ws = connect(url).await;
    send(
        &mut ws,
        ClientMsg::PaneStart {
            req: Some(9005),
            pane: pane.into(),
            kind: StartKind::Agent,
            message: Some(message.into()),
            agent: None,
            model: None,
            permission_mode: None,
            sandbox: None,
            dir: None,
        },
    )
    .await;
    loop {
        if let reply @ (ServerMsg::Started { req: 9005, .. }
        | ServerMsg::Error {
            req: Some(9005), ..
        }) = recv(&mut ws).await
        {
            return reply;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_streams_back_from_an_agent_pane_with_the_persons_config_and_the_brief() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    send(
        &mut ws,
        ClientMsg::AgentAttach {
            req: Some(1),
            agent: agent.clone(),
        },
    )
    .await;
    while !matches!(
        recv(&mut ws).await,
        ServerMsg::AgentAttached { req: Some(1), .. }
    ) {}
    send(
        &mut ws,
        ClientMsg::AgentSend {
            agent: agent.clone(),
            req: Some(2),
            text: "hello, show setup".into(),
        },
    )
    .await;
    let text = turn_text(&mut ws).await;
    assert!(text.contains("echo: hello, show setup"), "{text:?}");
    // The agent runs with the Claude config directory set for every agent, and Wheel's brief
    // appended to its system prompt, naming the pane it sits in.
    let setup = text
        .lines()
        .find_map(|l| l.strip_prefix("setup: config_dir="))
        .unwrap_or_else(|| panic!("{text:?}"));
    assert!(setup.ends_with("/agent-home"), "{setup}");
    assert!(
        text.contains("brief: You are running inside Wheel"),
        "{text:?}"
    );
    assert!(text.contains(&format!("(agent {agent})")), "{text:?}");
    assert!(text.contains("seat: You are the agent in pane"), "{text:?}");

    // A client that attaches afterwards gets the whole conversation, chunks merged.
    let mut late = connect(&url).await;
    send(
        &mut late,
        ClientMsg::AgentAttach {
            req: Some(3),
            agent: agent.clone(),
        },
    )
    .await;
    let events = loop {
        if let ServerMsg::AgentAttached { events, .. } = recv(&mut late).await {
            break events;
        }
    };
    assert_eq!(
        events[..2]
            .iter()
            .map(|e| e.event.clone())
            .collect::<Vec<_>>(),
        [
            AgentEvent::User {
                turn: 1,
                text: "hello, show setup".into()
            },
            AgentEvent::TurnStart { turn: 1 }
        ]
    );
    // The daemon stamps every live event with the time it arrived; turn 1 started after its
    // user message was recorded.
    assert!(events.iter().all(|e| e.at.is_some()), "{events:?}");
    assert!(events[1].at >= events[0].at, "{events:?}");
    assert!(events
        .iter()
        .any(|e| matches!(&e.event, AgentEvent::Text { text } if text.contains("echo: hello"))));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_permission_request_reaches_every_client_and_the_first_answer_wins() {
    let url = start_daemon().await;
    let mut asker = connect(&url).await;
    let mut other = connect(&url).await;
    let agent = ready_agent(&url).await;
    send(
        &mut asker,
        ClientMsg::AgentAttach {
            req: Some(1),
            agent: agent.clone(),
        },
    )
    .await;
    while !matches!(recv(&mut asker).await, ServerMsg::AgentAttached { .. }) {}
    send(
        &mut asker,
        ClientMsg::AgentSend {
            agent: agent.clone(),
            req: Some(2),
            text: "needs permission".into(),
        },
    )
    .await;

    // The other client never attached to the agent, and still sees the request.
    let perm = loop {
        if let ServerMsg::PermRequested { perm } = recv(&mut other).await {
            break perm;
        }
    };
    assert_eq!(perm.agent, agent);
    assert_eq!(perm.title, "rm -rf build");
    // The agent suggested a rule, so the request can also be allowed for good.
    let offered: Vec<&str> = perm.options.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(offered, ["allow", "allow_always", "deny"]);

    // The request names the tool call the agent announced just before asking. Agent events and
    // permission requests reach a client through separate forwarders, so either can arrive first.
    let (mut announced, mut gated) = (None, None);
    while announced.is_none() || gated.is_none() {
        match recv(&mut asker).await {
            ServerMsg::Agent {
                event:
                    StampedEvent {
                        event: AgentEvent::ToolCall { id, .. },
                        ..
                    },
                ..
            } => announced = Some(id),
            ServerMsg::PermRequested { perm } => gated = Some(perm.tool_call),
            _ => {}
        }
    }
    assert_eq!(announced.as_deref(), Some("call-1"));
    assert_eq!(gated.flatten(), announced);
    send(
        &mut other,
        ClientMsg::PermAnswer {
            req: Some(3),
            id: perm.id.clone(),
            choice: "allow".into(),
        },
    )
    .await;
    loop {
        match recv(&mut other).await {
            ServerMsg::Ok { req: 3 } => break,
            ServerMsg::Error { message, .. } => panic!("{message}"),
            _ => {}
        }
    }

    let text = turn_text(&mut asker).await;
    assert!(
        text.contains("permission: allow"),
        "the agent got the answer: {text:?}"
    );

    send(
        &mut asker,
        ClientMsg::PermAnswer {
            req: Some(4),
            id: perm.id.clone(),
            choice: "deny".into(),
        },
    )
    .await;
    loop {
        match recv(&mut asker).await {
            ServerMsg::Error {
                req: Some(4),
                message,
                ..
            } => {
                assert!(
                    message.contains(&format!("no waiting permission {}", perm.id)),
                    "{message}"
                );
                break;
            }
            ServerMsg::Ok { req: 4 } => panic!("a second answer was accepted"),
            _ => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_is_asked_one_at_a_time_and_every_pick_reaches_the_agent() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach_and_send(&mut ws, &agent, "ask a question").await;

    let first = next_perm(&mut ws).await;
    assert_eq!(first.title, "Which color?");
    assert_eq!(first.why.reason.as_deref(), Some("Color"));
    let offered: Vec<(&str, &str, Option<&str>)> = first
        .options
        .iter()
        .map(|o| (o.id.as_str(), o.kind.as_str(), o.description.as_deref()))
        .collect();
    assert_eq!(
        offered,
        [
            ("pick:0", "answer", Some("Warm")),
            ("pick:1", "answer", Some("Cool")),
            ("deny", "reject_once", None),
        ]
    );
    send(
        &mut ws,
        ClientMsg::PermAnswer { req: Some(20), id: first.id.clone(), choice: "pick:1".into() },
    )
    .await;
    // The second question is a new request; the tool call is not answered until it has one.
    let second = next_perm(&mut ws).await;
    assert_eq!(second.title, "Which size?");
    assert_ne!(second.id, first.id);
    send(
        &mut ws,
        ClientMsg::PermAnswer { req: Some(21), id: second.id.clone(), choice: "pick:0".into() },
    )
    .await;
    let text = turn_text(&mut ws).await;
    assert!(
        text.contains(r#"question: allow answers={"Which color?":"Blue","Which size?":"Small"}"#),
        "the agent got both answers: {text:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn skipping_a_question_refuses_the_tool_call() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach_and_send(&mut ws, &agent, "ask a question").await;
    let first = next_perm(&mut ws).await;
    send(
        &mut ws,
        ClientMsg::PermAnswer { req: Some(20), id: first.id.clone(), choice: "deny".into() },
    )
    .await;
    let text = turn_text(&mut ws).await;
    assert!(text.contains("question: deny"), "{text:?}");
    assert!(!text.contains("answers="), "{text:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_message_shows_at_once_and_starts_inside_the_running_turn() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    // Turn 1 waits on a permission answer, so turn 2 queues behind it.
    attach_and_send(&mut ws, &agent, "needs permission").await;
    let perm = next_perm(&mut ws).await;
    send(
        &mut ws,
        ClientMsg::AgentSend {
            agent: agent.clone(),
            req: Some(12),
            text: "second".into(),
        },
    )
    .await;
    loop {
        if let ServerMsg::Agent { event, .. } = recv(&mut ws).await {
            match event.event {
                AgentEvent::User { turn: 2, text } => {
                    assert_eq!(text, "second");
                    break;
                }
                other => assert!(
                    !matches!(
                        other,
                        AgentEvent::TurnEnd { .. } | AgentEvent::TurnStart { turn: 2 }
                    ),
                    "{other:?} came before the queued message"
                ),
            }
        }
    }

    // A client attaching now sees the queued message, not yet started.
    let mut late = connect(&url).await;
    send(
        &mut late,
        ClientMsg::AgentAttach {
            req: Some(3),
            agent: agent.clone(),
        },
    )
    .await;
    let events = loop {
        if let ServerMsg::AgentAttached { events, .. } = recv(&mut late).await {
            break events;
        }
    };
    let kinds: Vec<_> = events
        .iter()
        .map(|e| &e.event)
        .filter(|e| !matches!(e, AgentEvent::Text { .. } | AgentEvent::ToolCall { .. }))
        .cloned()
        .collect();
    assert_eq!(
        kinds,
        [
            AgentEvent::User {
                turn: 1,
                text: "needs permission".into()
            },
            AgentEvent::TurnStart { turn: 1 },
            AgentEvent::User {
                turn: 2,
                text: "second".into()
            },
        ]
    );

    send(
        &mut ws,
        ClientMsg::PermAnswer {
            req: None,
            id: perm.id,
            choice: "allow".into(),
        },
    )
    .await;
    // The agent takes the second message into the turn running, so it starts inside turn 1 and
    // both turns end together.
    let mut order = Vec::new();
    while !(order.contains(&"turn_end 1".to_string()) && order.contains(&"turn_end 2".to_string())) {
        if let ServerMsg::Agent { event, .. } = recv(&mut ws).await {
            match event.event {
                AgentEvent::TurnStart { turn } => order.push(format!("turn_start {turn}")),
                AgentEvent::TurnEnd { turn, .. } => order.push(format!("turn_end {turn}")),
                _ => {}
            }
        }
    }
    assert_eq!(order, ["turn_start 2", "turn_end 2", "turn_end 1"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_stops_one_turn_and_the_queued_message_still_runs() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    let cancel = |req| ClientMsg::AgentCancel {
        req: Some(req),
        agent: agent.clone(),
    };
    // With nothing running or queued, a cancel says so instead of replying ok.
    send(&mut ws, cancel(20)).await;
    loop {
        match recv(&mut ws).await {
            ServerMsg::Error {
                req: Some(20),
                message,
                ..
            } => {
                assert_eq!(message, format!("agent {agent} has no running turn to cancel"));
                break;
            }
            ServerMsg::Ok { req: 20 } => panic!("an idle cancel replied ok"),
            _ => {}
        }
    }

    attach_and_send(&mut ws, &agent, "needs permission").await;
    next_perm(&mut ws).await;
    send(
        &mut ws,
        ClientMsg::AgentSend {
            agent: agent.clone(),
            req: None,
            text: "second".into(),
        },
    )
    .await;
    send(&mut ws, cancel(21)).await;
    // The agent stops the turn waiting on the permission request. The reply and the agent events
    // come from different tasks, so the reply has no place in the order.
    let mut order = Vec::new();
    let mut replied = false;
    while order.last() != Some(&"turn_end 2 end_turn".to_string()) || !replied {
        match recv(&mut ws).await {
            ServerMsg::Agent { event, .. } => match event.event {
                AgentEvent::TurnStart { turn } => order.push(format!("turn_start {turn}")),
                AgentEvent::TurnEnd { turn, stop_reason } => {
                    order.push(format!("turn_end {turn} {stop_reason}"))
                }
                _ => {}
            },
            ServerMsg::Ok { req: 21 } => replied = true,
            ServerMsg::Error {
                req: Some(21),
                message,
                ..
            } => panic!("{message}"),
            _ => {}
        }
    }
    assert_eq!(
        order,
        [
            "turn_end 1 cancelled",
            "turn_start 2",
            "turn_end 2 end_turn"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_cancelled_while_still_queued_leaves_the_transcript() {
    let url = start_daemon().await;
    let agent = ready_agent(&url).await;
    cancelled_unread(&url, &agent, "slow start then essay").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_cancelled_off_the_queue_but_unechoed_leaves_the_transcript() {
    let url = start_daemon().await;
    let agent = ready_agent(&url).await;
    cancelled_unread(&url, &agent, "slow hooks then essay").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_prompt_cancelled_before_its_user_item_leaves_the_transcript() {
    let url = start_daemon().await;
    let agent = codex_agent(&url).await;
    cancelled_unread(&url, &agent, "slow start then essay").await;
}

/// Sends `text`, cancels it as its turn starts, and checks the agent's transcript keeps nothing of it.
async fn cancelled_unread(url: &str, agent: &str, text: &str) {
    let mut ws = connect(url).await;
    let agent = agent.to_string();
    attach_and_send(&mut ws, &agent, text).await;
    while !matches!(
        recv(&mut ws).await,
        ServerMsg::Agent { event: StampedEvent { event: AgentEvent::TurnStart { turn: 1 }, .. }, .. }
    ) {}
    assert!(matches!(agent_cancel(&mut ws, &agent, 30).await, ServerMsg::Ok { .. }));
    // The agent kept nothing of the prompt, so every client is told to drop it, and the turn
    // ends with no `turn_end` of its own.
    loop {
        if let ServerMsg::Agent { event, .. } = recv(&mut ws).await {
            match event.event {
                AgentEvent::Retract { turn: 1 } => break,
                AgentEvent::TurnEnd { turn: 1, stop_reason } => {
                    panic!("the dropped prompt's turn ended as {stop_reason}")
                }
                _ => {}
            }
        }
    }
    send(&mut ws, ClientMsg::AgentSend { agent: agent.clone(), req: None, text: "second".into() }).await;
    while !matches!(
        recv(&mut ws).await,
        ServerMsg::Agent { event: StampedEvent { event: AgentEvent::TurnEnd { turn: 2, .. }, .. }, .. }
    ) {}
    // A client attaching now sees only the message the agent has.
    let mut late = connect(url).await;
    send(&mut late, ClientMsg::AgentAttach { req: Some(31), agent: agent.clone() }).await;
    let events = loop {
        if let ServerMsg::AgentAttached { req: Some(31), events, .. } = recv(&mut late).await {
            break events;
        }
    };
    let shown: Vec<String> = events
        .iter()
        .filter_map(|e| match &e.event {
            AgentEvent::User { turn, text } => Some(format!("{turn} {text}")),
            AgentEvent::TurnStart { turn } => Some(format!("turn_start {turn}")),
            AgentEvent::TurnEnd { turn, .. } => Some(format!("turn_end {turn}")),
            _ => None,
        })
        .collect();
    assert_eq!(shown, ["2 second", "turn_start 2", "turn_end 2"]);
}

async fn attach_and_send(ws: &mut Ws, agent: &str, text: &str) {
    send(
        ws,
        ClientMsg::AgentAttach {
            req: Some(10),
            agent: agent.into(),
        },
    )
    .await;
    while !matches!(
        recv(ws).await,
        ServerMsg::AgentAttached { req: Some(10), .. }
    ) {}
    send(
        ws,
        ClientMsg::AgentSend {
            agent: agent.into(),
            req: Some(11),
            text: text.into(),
        },
    )
    .await;
}

/// The agent's config options as the daemon last had them, read through an attach.
async fn config_of(ws: &mut Ws, agent: &str, req: u64) -> Vec<wheel_proto::ConfigOption> {
    send(
        ws,
        ClientMsg::AgentAttach {
            req: Some(req),
            agent: agent.into(),
        },
    )
    .await;
    loop {
        if let ServerMsg::AgentAttached {
            req: Some(got),
            config,
            ..
        } = recv(ws).await
        {
            if got == req {
                return config;
            }
        }
    }
}

async fn send_config_set(ws: &mut Ws, agent: &str, req: u64, config: &str, value: &str) {
    send(
        ws,
        ClientMsg::AgentConfigSet {
            req: Some(req),
            agent: agent.into(),
            config: config.into(),
            value: value.into(),
        },
    )
    .await;
}

/// Set one option and wait for the refusal answering it, which must name `needle`.
async fn config_set_refused(
    ws: &mut Ws,
    agent: &str,
    req: u64,
    config: &str,
    value: &str,
    needle: &str,
) {
    send_config_set(ws, agent, req, config, value).await;
    loop {
        if let ServerMsg::Error {
            req: Some(got),
            message,
            ..
        } = recv(ws).await
        {
            if got == req {
                assert!(message.contains(needle), "{message}");
                return;
            }
        }
    }
}

fn current(options: &[wheel_proto::ConfigOption], id: &str) -> String {
    let option = options
        .iter()
        .find(|option| option.id == id)
        .unwrap_or_else(|| panic!("no config option {id} in {options:?}"));
    match &option.kind {
        wheel_proto::ConfigKind::Select { current, .. } => current.clone(),
        wheel_proto::ConfigKind::Boolean { current } => current.to_string(),
        wheel_proto::ConfigKind::Unknown => "unknown".into(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agents_config_options_arrive_and_a_set_moves_one() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;

    let options = config_of(&mut ws, &agent, 1).await;
    let mut ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["mode", "model", "output_style"]);
    assert_eq!(current(&options, "model"), "default");

    send_config_set(&mut ws, &agent, 2, "model", "sonnet").await;
    // The change reaches every connection as a broadcast, not only the setter's reply.
    let mut broadcast = None;
    let mut acked = false;
    while !acked || broadcast.is_none() {
        match recv(&mut ws).await {
            ServerMsg::Ok { req: 2 } => acked = true,
            ServerMsg::AgentConfig { agent, options } if agent == agent => {
                broadcast = Some(options)
            }
            _ => {}
        }
    }
    assert_eq!(current(&broadcast.unwrap(), "model"), "sonnet");
    assert_eq!(
        current(&config_of(&mut ws, &agent, 3).await, "model"),
        "sonnet"
    );

    // A value the agent does not offer is refused, and nothing moves.
    config_set_refused(
        &mut ws,
        &agent,
        4,
        "model",
        "no-such-model",
        "no-such-model",
    )
    .await;
    assert_eq!(
        current(&config_of(&mut ws, &agent, 5).await, "model"),
        "sonnet"
    );

    // An option the agent never named never reaches it.
    config_set_refused(&mut ws, &agent, 6, "not-an-option", "x", "not-an-option").await;

    // The model now set takes effort levels, so their control arrives and takes a set.
    let mut shown = false;
    for (req, ()) in (7..).zip(common::until_hung()) {
        shown = config_of(&mut ws, &agent, req).await.iter().any(|o| o.id == "effort");
        if shown {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(shown, "no effort control after choosing a model with effort levels");
    let options = config_of(&mut ws, &agent, 299).await;
    assert_eq!(options.iter().filter(|o| o.id == "effort").count(), 1, "{options:?}");
    send_config_set(&mut ws, &agent, 300, "effort", "high").await;
    while !matches!(recv(&mut ws).await, ServerMsg::Ok { req: 300 }) {}
    assert_eq!(current(&config_of(&mut ws, &agent, 301).await, "effort"), "high");
    for (req, id, value) in [(302, "output_style", "Concise"), (304, "fast_mode", "on")] {
        send_config_set(&mut ws, &agent, req, id, value).await;
        while !matches!(recv(&mut ws).await, ServerMsg::Ok { req: ok } if ok == req) {}
        assert_eq!(current(&config_of(&mut ws, &agent, req + 1).await, id), value);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ping_is_answered_while_a_request_is_still_being_handled() {
    let dir = std::env::temp_dir().join(format!("wheel-agents-ping-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let fake = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let (url, _, _daemon) = start_daemon_with(fake, Some(dir.join("state.json"))).await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    config_of(&mut ws, &agent, 1).await;
    std::fs::write(dir.join("agent-home/slow-model"), "").unwrap();

    send_config_set(&mut ws, &agent, 2, "model", "sonnet").await;
    ws.stream.send(Message::Ping(Default::default())).await.unwrap();
    // The request takes 3 s: its reply ahead of the pong means the ping waited for it.
    loop {
        match ws.stream.next().await.unwrap().unwrap() {
            Message::Pong(_) => break,
            Message::Text(text) => {
                let msg: ServerMsg = serde_json::from_str(&text).unwrap();
                assert!(!matches!(msg, ServerMsg::Ok { req: 2 } | ServerMsg::Error { req: Some(2), .. }), "the pong waited for the request: {msg:?}");
            }
            _ => {}
        }
    }
}

/// Every `mode` event in `agent`'s transcript, read through a fresh attach.
async fn mode_events(url: &str, agent: &str, req: u64) -> Vec<String> {
    let mut ws = connect(url).await;
    send(
        &mut ws,
        ClientMsg::AgentAttach {
            req: Some(req),
            agent: agent.into(),
        },
    )
    .await;
    loop {
        if let ServerMsg::AgentAttached { events, .. } = recv(&mut ws).await {
            return events
                .into_iter()
                .filter_map(|e| match e.event {
                    AgentEvent::Mode { mode } => Some(mode),
                    _ => None,
                })
                .collect();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mode_change_folds_into_the_mode_option_and_not_the_transcript() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    assert_eq!(
        current(&config_of(&mut ws, &agent, 1).await, "mode"),
        "default"
    );

    attach_and_send(&mut ws, &agent, "switch mode").await;
    turn_text(&mut ws).await;
    assert_eq!(
        current(&config_of(&mut ws, &agent, 3).await, "mode"),
        "plan"
    );
    assert_eq!(mode_events(&url, &agent, 4).await, Vec::<String>::new());
}

/// The first footer broadcast for `agent` that counts `shells` and `agents`; earlier ones, such as
/// the one sent when the agent starts, are skipped.
async fn footer_until(ws: &mut Ws, agent: &str, done: impl Fn(&wheel_proto::AgentFooter) -> bool) -> wheel_proto::AgentFooter {
    loop {
        if let ServerMsg::AgentFooter { agent: a, footer } = recv(ws).await {
            if a == agent && done(&footer) {
                return footer;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_workflow_reaches_clients_with_its_agents() {
    use wheel_proto::{StepState, TaskKind};
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;

    attach_and_send(&mut ws, &agent, "start workflow").await;
    let footer = footer_until(&mut ws, &agent, |f| f.tasks.first().is_some_and(|t| !t.steps.is_empty())).await;
    let wf = &footer.tasks[0];
    assert_eq!((wf.id.as_str(), wf.kind, wf.name.as_str()), ("wf-1", TaskKind::Agent, "wrap-up"));
    assert_eq!((wf.tokens, wf.summary.as_deref()), (Some(350700), Some("Wrap up the branch")));
    let steps: Vec<(&str, Option<&str>, StepState)> = wf.steps.iter().map(|s| (s.label.as_str(), s.phase.as_deref(), s.state)).collect();
    assert_eq!(steps, [
        ("tracking", Some("Review"), StepState::Done),
        ("docs", Some("Review"), StepState::Done),
        ("bugs", Some("Review"), StepState::Running),
        ("commit", Some("Land"), StepState::Queued),
    ]);
}

#[tokio::test(flavor = "multi_thread")]
async fn running_background_tasks_reach_clients_with_command_call_and_live_output() {
    use wheel_proto::TaskKind;
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;

    attach_and_send(&mut ws, &agent, "start background").await;
    // The ambient monitor in the agent's list is not work, so it is not a task. The command's
    // row has its command, its call and the last lines of the file its result names; the
    // subagent's has its brief and progress.
    let footer = footer_until(&mut ws, &agent, |f| {
        f.tasks.len() == 3
            && f.tasks[0].tail.len() == 3
            && f.tasks[1].tool_uses.is_some()
    })
    .await;
    let shell = &footer.tasks[0];
    assert_eq!((shell.id.as_str(), shell.kind), ("bash-1", TaskKind::Shell));
    assert_eq!(shell.name, "Build the Release app");
    assert_eq!(shell.command.as_deref(), Some("make deploy-client"));
    assert_eq!(shell.call.as_deref(), Some("bg-call-1"));
    assert_eq!(shell.tail, vec!["line 1", "line 2", "line 3"]);
    assert_eq!(shell.output_bytes, 32);
    // The percentage is the progress code the command printed, which its lines do not show.
    assert_eq!(shell.percent, Some(42));
    assert!(shell.started_ms > 0 && shell.last_output_ms.is_some());
    let sub = &footer.tasks[1];
    assert_eq!((sub.kind, sub.name.as_str()), (TaskKind::Agent, "Explore: find callers"));
    assert_eq!(sub.command.as_deref(), Some("Find every caller of AgentFooter"));
    assert_eq!((sub.tool_uses, sub.last_tool.as_deref(), sub.tokens), (Some(2), Some("Bash"), Some(26666)));
    assert_eq!(footer.tasks[2].name, "code-reviewer: review the diff");

    // A write to the output file reaches every client.
    let path = shell.output_path.clone().unwrap();
    let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
    std::io::Write::write_all(&mut file, b"\x1b]9;4;1;90\x07line 4\n").unwrap();
    drop(file);
    let footer = footer_until(&mut ws, &agent, |f| f.tasks.first().is_some_and(|t| t.tail.last().map(String::as_str) == Some("line 4"))).await;
    assert_eq!((footer.tasks[0].output_bytes, footer.tasks[0].percent), (50, Some(90)));
    assert_eq!(footer.tasks[1].percent, None);

    // The full output is read on request.
    send(&mut ws, ClientMsg::TaskOutput { req: Some(41), agent: agent.clone(), task: "bash-1".into() }).await;
    loop {
        match recv(&mut ws).await {
            ServerMsg::TaskOutput { req: 41, text, truncated } => {
                assert_eq!(text, "line 1\nline 2\nline 3\nline 4\n");
                assert!(!truncated);
                break;
            }
            ServerMsg::Error { req: Some(41), message, .. } => panic!("task output failed: {message}"),
            _ => {}
        }
    }

    // Stopping the command asks the agent; it leaves the running list for the finished one,
    // stopped, with the last lines it wrote.
    // The footer the stop causes can arrive before the reply, so `client_op` keeps it.
    client_op(&mut ws, 43, ClientMsg::TaskStop { req: Some(43), agent: agent.clone(), task: "bash-1".into() }).await;
    let footer = footer_until(&mut ws, &agent, |f| f.tasks.len() == 2 && f.finished.len() == 1).await;
    assert!(footer.stops_tasks, "Claude Code stops one task on request");
    let stopped = &footer.finished[0];
    assert_eq!(stopped.id, "bash-1");
    let end = stopped.end.clone().expect("a finished task has its end");
    assert_eq!((end.status, end.exit_code), (wheel_proto::TaskStatus::Stopped, None));
    assert!(end.ended_ms >= stopped.started_ms);
    assert_eq!(stopped.tail.last().map(String::as_str), Some("line 4"));
    assert!(footer.tasks.iter().all(|t| t.end.is_none()));
    send(&mut ws, ClientMsg::TaskStop { req: Some(44), agent: agent.clone(), task: "bash-1".into() }).await;
    loop {
        if let ServerMsg::Error { req: Some(44), message, .. } = recv(&mut ws).await {
            assert_eq!(message, "no running background task bash-1");
            break;
        }
    }

    attach_and_send(&mut ws, &agent, "end background").await;
    footer_until(&mut ws, &agent, |f| f.tasks.is_empty()).await;
    send(&mut ws, ClientMsg::TaskOutput { req: Some(42), agent: agent.clone(), task: "bash-1".into() }).await;
    loop {
        if let ServerMsg::Error { req: Some(42), message, .. } = recv(&mut ws).await {
            assert_eq!(message, "no running background task bash-1");
            break;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ended_background_tasks_are_kept_with_their_status_and_exit_code() {
    use wheel_proto::TaskStatus;
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach_and_send(&mut ws, &agent, "start background").await;
    footer_until(&mut ws, &agent, |f| f.tasks.len() == 3).await;
    // The command's end arrives before it leaves the list, the subagents' after: both reach it.
    attach_and_send(&mut ws, &agent, "end background").await;
    let footer = footer_until(&mut ws, &agent, |f| {
        f.tasks.is_empty()
            && f.finished.len() == 3
            && f.finished.iter().all(|t| t.end.as_ref().is_some_and(|e| e.status != TaskStatus::Ended))
    })
    .await;
    let failed = footer.finished.iter().find(|t| t.id == "bash-1").unwrap();
    let end = failed.end.clone().unwrap();
    assert_eq!((end.status, end.exit_code), (TaskStatus::Failed, Some(2)));
    assert_eq!(failed.tail, vec!["line 1", "line 2", "line 3"]);
    for id in ["agent-1", "agent-2"] {
        let done = footer.finished.iter().find(|t| t.id == id).unwrap();
        assert_eq!(done.end.as_ref().map(|e| e.status), Some(TaskStatus::Completed));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thought_streams_in_chunks_and_is_stored_whole() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach_and_send(&mut ws, &agent, "reflect").await;
    let mut live = Vec::new();
    loop {
        match recv(&mut ws).await {
            ServerMsg::Agent {
                event:
                    StampedEvent {
                        event: event @ AgentEvent::Thought { .. },
                        ..
                    },
                ..
            } => live.push(event),
            ServerMsg::Agent {
                event:
                    StampedEvent {
                        event: AgentEvent::TurnEnd { .. },
                        ..
                    },
                ..
            } => break,
            _ => {}
        }
    }
    let expected = [
        AgentEvent::Thought {
            text: "pondering ".into(),
        },
        AgentEvent::Thought {
            text: "the question".into(),
        },
    ];
    assert_eq!(live, expected);

    // The stored transcript merges the thought chunks into one event.
    let mut late = connect(&url).await;
    send(
        &mut late,
        ClientMsg::AgentAttach {
            req: Some(3),
            agent: agent.clone(),
        },
    )
    .await;
    let events = loop {
        if let ServerMsg::AgentAttached { events, .. } = recv(&mut late).await {
            break events;
        }
    };
    let stored: Vec<_> = events
        .into_iter()
        .map(|e| e.event)
        .filter(|e| matches!(e, AgentEvent::Thought { .. }))
        .collect();
    assert_eq!(
        stored,
        [AgentEvent::Thought {
            text: "pondering the question".into()
        }]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_call_carries_its_diff_and_its_result_keeps_it() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach_and_send(&mut ws, &agent, "show a diff").await;
    let mut tools = Vec::new();
    loop {
        match recv(&mut ws).await {
            ServerMsg::Agent {
                event:
                    StampedEvent {
                        event:
                            event @ (AgentEvent::ToolCall { .. } | AgentEvent::ToolUpdate { .. }),
                        ..
                    },
                ..
            } => tools.push(event),
            ServerMsg::Agent {
                event:
                    StampedEvent {
                        event: AgentEvent::TurnEnd { .. },
                        ..
                    },
                ..
            } => break,
            _ => {}
        }
    }
    let diff = |new: &str| ToolContent::Diff {
        path: "src/a.rs".into(),
        old_text: Some("one\n".into()),
        new_text: new.into(),
    };
    let expected = [
        AgentEvent::ToolCall {
            id: "call-2".into(),
            title: "Edit src/a.rs".into(),
            tool_kind: "edit".into(),
            status: "pending".into(),
            content: vec![diff("two\n")],
            detail: None,
        },
        AgentEvent::ToolUpdate {
            id: "call-2".into(),
            title: None,
            status: Some("completed".into()),
            content: None,
            exit_code: None,
        },
    ];
    assert_eq!(tools, expected);

    // The stored transcript keeps both, so a client attaching later folds the same content.
    let mut late = connect(&url).await;
    send(
        &mut late,
        ClientMsg::AgentAttach {
            req: Some(3),
            agent: agent.clone(),
        },
    )
    .await;
    let events = loop {
        if let ServerMsg::AgentAttached { events, .. } = recv(&mut late).await {
            break events;
        }
    };
    let stored: Vec<_> = events
        .into_iter()
        .map(|e| e.event)
        .filter(|e| {
            matches!(
                e,
                AgentEvent::ToolCall { .. } | AgentEvent::ToolUpdate { .. }
            )
        })
        .collect();
    assert_eq!(stored, expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_turn_withdraws_its_permission_request() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach_and_send(&mut ws, &agent, "needs permission").await;
    let perm = loop {
        if let ServerMsg::PermRequested { perm } = recv(&mut ws).await {
            break perm;
        }
    };
    send(
        &mut ws,
        ClientMsg::AgentCancel {
            req: Some(12),
            agent: agent.clone(),
        },
    )
    .await;
    // Every client hears the request is gone, and the agent is told it was cancelled.
    loop {
        if let ServerMsg::PermResolved { id, choice } = recv(&mut ws).await {
            assert_eq!(id, perm.id);
            assert_eq!(choice, "withdrawn");
            break;
        }
    }
    // The agent was told too: the turn ends as cancelled.
    loop {
        if let ServerMsg::Agent {
            event:
                StampedEvent {
                    event: AgentEvent::TurnEnd { stop_reason, .. },
                    ..
                },
            ..
        } = recv(&mut ws).await
        {
            assert_eq!(stop_reason, "cancelled");
            break;
        }
    }
    send(
        &mut ws,
        ClientMsg::PermAnswer {
            req: Some(13),
            id: perm.id.clone(),
            choice: "allow".into(),
        },
    )
    .await;
    loop {
        match recv(&mut ws).await {
            ServerMsg::Error { req: Some(13), .. } => break,
            ServerMsg::Ok { req: 13 } => panic!("a withdrawn request accepted an answer"),
            _ => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crashed_agent_is_restarted_and_keeps_working() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach_and_send(&mut ws, &agent, "die now").await;
    loop {
        if let ServerMsg::Agent {
            event:
                StampedEvent {
                    event: AgentEvent::Error { turn: None, .. },
                    ..
                },
            ..
        } = recv(&mut ws).await
        {
            break;
        }
    }
    let waited = agent_wait(&mut ws, &agent, common::HANG.as_secs_f64(), 19).await;
    assert!(
        matches!(waited, ServerMsg::AgentWaited { ready: true, .. }),
        "{waited:?}"
    );
    send(
        &mut ws,
        ClientMsg::AgentSend {
            agent: agent.clone(),
            req: Some(20),
            text: "back again".into(),
        },
    )
    .await;
    let text = turn_text(&mut ws).await;
    assert!(text.contains("echo: back again"), "{text:?}");
}

/// Attach `ws` to `agent` and wait for its transcript.
async fn attach(ws: &mut Ws, agent: &str, req: u64) -> Vec<AgentEvent> {
    attach_stamped(ws, agent, req)
        .await
        .into_iter()
        .map(|e| e.event)
        .collect()
}

/// Like `attach`, keeping each event's time stamp.
async fn attach_stamped(ws: &mut Ws, agent: &str, req: u64) -> Vec<StampedEvent> {
    send(
        ws,
        ClientMsg::AgentAttach {
            req: Some(req),
            agent: agent.into(),
        },
    )
    .await;
    loop {
        match recv(ws).await {
            ServerMsg::AgentAttached {
                req: Some(r),
                events,
                ..
            } if r == req => return events,
            ServerMsg::Error {
                req: Some(r),
                message,
                ..
            } if r == req => panic!("attach {agent}: {message}"),
            _ => {}
        }
    }
}

/// Waits short enough that a test never sleeps through a real backoff; five tries as in
/// production.
fn quick() -> wheeld::AgentTiming {
    let mut timing = wheeld::AgentTiming::default();
    timing.restart.backoff = Duration::from_millis(10);
    timing.restart.backoff_max = Duration::from_millis(40);
    timing
}

/// `pane_start` with `dir`, as the reply came.
async fn pane_start_in(url: &str, pane: &str, dir: &str) -> ServerMsg {
    let mut ws = connect(url).await;
    send(
        &mut ws,
        ClientMsg::PaneStart {
            req: Some(9006),
            pane: pane.into(),
            kind: StartKind::Agent,
            message: None,
            agent: None,
            model: None,
            permission_mode: None,
            sandbox: None,
            dir: Some(dir.into()),
        },
    )
    .await;
    loop {
        if let reply @ (ServerMsg::Started { req: 9006, .. }
        | ServerMsg::Error {
            req: Some(9006), ..
        }) = recv(&mut ws).await
        {
            return reply;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_started_with_a_directory_runs_there_and_the_pane_says_so() {
    let url = start_daemon().await;
    let worktree = std::env::temp_dir().join(format!("wheel-dir-{}", std::process::id()));
    std::fs::create_dir_all(&worktree).unwrap();
    // A pane holds the resolved path, and macOS's temp directory is behind a symlink.
    let worktree = std::fs::canonicalize(worktree).unwrap();
    let (_, pane) = space(&url, "/tmp").await;

    let relative = pane_start_in(&url, &pane, "some/where").await;
    let ServerMsg::Error { message, .. } = relative else {
        panic!("{relative:?}")
    };
    assert!(message.contains("not an absolute path"), "{message}");
    let missing = pane_start_in(&url, &pane, "/no/such/dir/anywhere").await;
    let ServerMsg::Error { message, .. } = missing else {
        panic!("{missing:?}")
    };
    assert!(message.contains("not an existing directory"), "{message}");

    let started = pane_start_in(&url, &pane, worktree.to_str().unwrap()).await;
    assert!(matches!(started, ServerMsg::Started { .. }), "{started:?}");
    let mut ws = connect(&url).await;
    send(
        &mut ws,
        ClientMsg::PaneInfo {
            req: Some(9007),
            pane: pane.clone(),
        },
    )
    .await;
    let fields = loop {
        if let ServerMsg::PaneInfo { fields, .. } = recv(&mut ws).await {
            break fields;
        }
    };
    let directory = fields.iter().find(|f| f.label == "Directory").map(|f| f.value.clone());
    assert_eq!(directory.as_deref(), worktree.to_str());
    std::fs::remove_dir(&worktree).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_whose_directory_is_gone_gives_up_and_says_why() {
    let (url, _, _) =
        start_daemon_timed(env!("CARGO_BIN_EXE_wheel-fake-agent"), None, quick()).await;
    let dir = std::env::temp_dir().join(format!("wheel-gone-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (_, pane) = space(&url, dir.to_str().unwrap()).await;
    std::fs::remove_dir(&dir).unwrap();

    // A folder that is gone stays gone on every restart, so the first failed start ends it.
    let reply = pane_start_reply(&url, &pane, "first task").await;
    let ServerMsg::Error { message: text, .. } = reply else {
        panic!("{reply:?}")
    };
    assert!(
        text.contains("could not start: ") && text.contains("is not a directory."),
        "{text}"
    );
    assert!(!text.contains("gave up after"), "{text}");
    let agent = text.split_whitespace().nth(1).unwrap();
    let layout = layout(&url).await;
    let state = &layout["spaces"][0]["root"]["state"];
    assert_eq!(layout["spaces"][0]["root"]["agent"], agent, "{layout}");
    assert_eq!(state["phase"], "gave_up", "{layout}");
    assert_eq!(state["tries"], 1, "{layout}");
    assert!(
        state["message"]
            .as_str()
            .unwrap()
            .ends_with("is not a directory"),
        "{state}"
    );
    // An agent that gave up takes no messages.
    let mut ws = connect(&url).await;
    send(
        &mut ws,
        ClientMsg::AgentSend {
            req: Some(1),
            agent: agent.into(),
            text: "anyone?".into(),
        },
    )
    .await;
    loop {
        match recv(&mut ws).await {
            ServerMsg::Error {
                req: Some(1),
                message,
                ..
            } => {
                assert!(
                    message.contains(&format!("agent {agent} is gave_up after 1 tries")),
                    "{message}"
                );
                break;
            }
            ServerMsg::AgentQueued { req: 1, .. } => {
                panic!("an agent that gave up took a message")
            }
            _ => {}
        }
    }
    // The refused message was never queued.
    let events = attach(&mut ws, agent, 2).await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::User { text, .. } if text == "anyone?")),
        "a refused message was queued: {events:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_was_ready_before_it_stopped_starts_its_count_over() {
    let mut timing = quick();
    timing.restart.tries = 2;
    let (url, _, _) =
        start_daemon_timed(env!("CARGO_BIN_EXE_wheel-fake-agent"), None, timing).await;
    let (_, agent) = agent_pane(&url, Some("first task")).await;
    let mut ws = connect(&url).await;
    // Three stops in a row, each after the agent was ready: with two tries allowed, a count
    // that did not start over would have given up on the second.
    for round in 0..3u64 {
        send(
            &mut ws,
            ClientMsg::AgentSend {
                req: Some(100 + round),
                agent: agent.clone(),
                text: "die now".into(),
            },
        )
        .await;
        loop {
            match recv(&mut ws).await {
                ServerMsg::Error {
                    req: Some(r),
                    message,
                    ..
                } if r == 100 + round => panic!("send refused in round {round}: {message}"),
                ServerMsg::AgentStateChanged {
                    agent: s,
                    state: AgentState::GaveUp { tries, message },
                    ..
                } if s == agent => {
                    panic!("gave up after {tries} tries in round {round}: {message}")
                }
                ServerMsg::AgentStateChanged {
                    agent: s,
                    state: AgentState::Failed { .. },
                    ..
                } if s == agent => break,
                _ => {}
            }
        }
        loop {
            if let ServerMsg::AgentStateChanged {
                agent: s,
                state: AgentState::Ready,
                ..
            } = recv(&mut ws).await
            {
                if s == agent {
                    break;
                }
            }
        }
    }
}

/// An agent program that reads its input and never answers `initialize`, whatever arguments it
/// is given, so its agent stays starting.
fn never_ready_agent() -> String {
    let path = std::env::temp_dir().join(format!("wheel-never-ready-{}", std::process::id()));
    if !path.exists() {
        std::fs::write(&path, "#!/bin/sh\nexec cat > /dev/null\n").unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
    }
    path.display().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn start_pane_returns_starting_when_the_agent_is_not_ready_in_time() {
    let mut timing = quick();
    timing.start_wait = Duration::from_millis(200);
    let (url, _, _) = start_daemon_timed(&never_ready_agent(), None, timing).await;
    let (_, pane) = space(&url, "/tmp").await;
    // The agent never answers, so a reply at all means the wait ran out.
    let reply = pane_start_reply(&url, &pane, "first task").await;
    let ServerMsg::Started {
        agent: Some(agent),
        state: Some(AgentState::Starting),
        ..
    } = reply
    else {
        panic!("{reply:?}")
    };
    assert!(!agent.is_empty());
}

/// Wait for the next permission request any client is shown.
async fn next_perm(ws: &mut Ws) -> wheel_proto::PermInfo {
    loop {
        if let ServerMsg::PermRequested { perm } = recv(ws).await {
            return perm;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_asks_under_its_own_name_and_its_pane_closing_withdraws_the_request() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let other = ready_agent(&url).await;
    let (pane, agent) = agent_pane(&url, None).await;
    attach(&mut ws, &other, 1).await;
    attach(&mut ws, &agent, 2).await;
    // Asked only once attached: `attach` drops the daemon-wide messages it reads past, so a
    // request raised before it returned would never reach `next_perm`.
    send(
        &mut ws,
        ClientMsg::AgentSend {
            req: Some(5),
            agent: agent.clone(),
            text: "needs permission".into(),
        },
    )
    .await;

    let perm = next_perm(&mut ws).await;
    assert_eq!(
        (perm.agent.as_str(), perm.tool_call.as_deref()),
        (agent.as_str(), Some("call-1"))
    );
    send(
        &mut ws,
        ClientMsg::PermAnswer {
            req: None,
            id: perm.id,
            choice: "allow".into(),
        },
    )
    .await;
    // The answer reaches the agent; the other agent, attached on the same connection, hears
    // nothing.
    let mut text = String::new();
    loop {
        match recv(&mut ws).await {
            ServerMsg::Agent { agent: s, event } if s == agent => match event.event {
                AgentEvent::Text { text: chunk } => text.push_str(&chunk),
                AgentEvent::TurnEnd { turn: 1, .. } => break,
                _ => {}
            },
            ServerMsg::Agent { agent: s, event } => panic!("{s} got {event:?}"),
            _ => {}
        }
    }
    assert!(text.contains("permission: allow"), "{text:?}");

    // Two agents' requests wait side by side.
    for (agent, req) in [(agent.as_str(), 3), (other.as_str(), 4)] {
        send(
            &mut ws,
            ClientMsg::AgentSend {
                req: Some(req),
                agent: agent.into(),
                text: "needs permission".into(),
            },
        )
        .await;
    }
    let first = next_perm(&mut ws).await;
    let second = next_perm(&mut ws).await;
    let (agent_perm, other_perm) = if first.agent == agent {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(
        (agent_perm.agent.as_str(), other_perm.agent.as_str()),
        (agent.as_str(), other.as_str())
    );

    // Closing the agent's pane withdraws its request and leaves the other's.
    // The withdrawal can reach this connection before the close's own reply, so both are read in
    // one loop.
    send(&mut ws, ClientMsg::PaneClose { req: Some(6), pane, force: false }).await;
    let (mut closed, mut withdrawn) = (false, false);
    while !(closed && withdrawn) {
        match recv(&mut ws).await {
            ServerMsg::PermResolved { id, choice } => {
                assert_eq!((id, choice.as_str()), (agent_perm.id.clone(), "withdrawn"));
                withdrawn = true;
            }
            ServerMsg::Ok { req: 6 } => closed = true,
            ServerMsg::Error {
                req: Some(6),
                message,
                ..
            } => panic!("op 6 failed: {message}"),
            _ => {}
        }
    }
    send(&mut ws, ClientMsg::Status { req: Some(7) }).await;
    let perms = loop {
        if let ServerMsg::Status {
            req: Some(7),
            perms,
            ..
        } = recv(&mut ws).await
        {
            break perms;
        }
    };
    assert_eq!(perms, vec![other_perm]);
}

/// `server.icon` shows in `status.host.icon`: empty until set, then the icon every client draws.
#[tokio::test(flavor = "multi_thread")]
async fn the_server_icon_setting_reaches_status_host() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    async fn host_icon(ws: &mut Ws, req: u64) -> String {
        send(ws, ClientMsg::Status { req: Some(req) }).await;
        loop {
            if let ServerMsg::Status { req: Some(r), host, .. } = recv(ws).await {
                if r == req {
                    return host.icon;
                }
            }
        }
    }
    assert_eq!(host_icon(&mut ws, 9701).await, "");
    send(
        &mut ws,
        ClientMsg::SettingSet { req: Some(9702), key: "server.icon".into(), value: "rack".into(), space: None, machine: true },
    )
    .await;
    loop {
        if matches!(recv(&mut ws).await, ServerMsg::Settings { req: Some(9702), .. }) {
            break;
        }
    }
    assert_eq!(host_icon(&mut ws, 9703).await, "rack");
}

/// Everything a terminal's stream sends until it contains `needle`, or [`common::HANG`] passes.
async fn output_until(stream: &mut common::TermWs, needle: &str) -> String {
    let mut text = String::new();
    let until = tokio::time::Instant::now() + common::HANG;
    while !text.contains(needle) {
        match tokio::time::timeout_at(until, common::term_next(stream)).await {
            Ok(common::TermFrame::Bytes(bytes)) => text.push_str(&String::from_utf8_lossy(&bytes)),
            Ok(common::TermFrame::Said(_)) => {}
            Ok(common::TermFrame::Closed) | Err(_) => break,
        }
    }
    text
}

/// Attach to `agent` until a notice is up over it; returns the notice and the transcript that
/// came with the attach.
async fn notice_when_up(ws: &mut Ws, agent: &str) -> (String, Vec<AgentEvent>) {
    for (req, ()) in (100..).zip(common::until_hung()) {
        let events = attach(ws, agent, req).await;
        let up = tokio::time::timeout(Duration::from_millis(300), async {
            loop {
                if let ServerMsg::AgentNotice {
                    agent: s,
                    notice: Some(notice),
                } = recv(ws).await
                {
                    if s == agent {
                        return notice;
                    }
                }
            }
        })
        .await;
        if let Ok(notice) = up {
            return (notice, events);
        }
    }
    panic!("no notice came up over {agent}");
}

/// Attach to `agent`, and again after each thing it sends, until its transcript satisfies `done`;
/// returns that transcript.
async fn transcript_when(
    ws: &mut Ws,
    agent: &str,
    done: impl Fn(&[AgentEvent]) -> bool,
) -> Vec<AgentEvent> {
    for req in 100.. {
        let events = attach(ws, agent, req).await;
        if done(&events) {
            return events;
        }
        // A resumed conversation's history arrives as a transcript of its own, asked by nobody.
        while !matches!(recv(ws).await, ServerMsg::Agent { agent: from, .. } | ServerMsg::AgentAttached { agent: from, req: None, .. } if from == agent) {}
    }
    unreachable!()
}

/// A daemon with an agent whose first task has finished, then a second daemon restarted on the
/// same state file, after `between` runs; returns the second daemon's url, the agent's name and
/// the conversation id the pane held before the second daemon could change it.
async fn restart_with_an_agent(
    command: &str,
    dir: &std::path::Path,
    between: impl FnOnce(),
) -> (String, String, String) {
    let state_file = dir.join("spaces.json");
    let (url, _, first_daemon) = start_daemon_with(command, Some(state_file.clone())).await;
    let (_, pane) = space(&url, "/tmp").await;
    let agent = start_agent(&url, &pane, Some("first task")).await;
    let mut ws = connect(&url).await;
    transcript_when(&mut ws, &agent, |events| {
        events.contains(&AgentEvent::TurnEnd {
            turn: 1,
            stop_reason: "end_turn".into(),
        })
    })
    .await;
    // The pane saved the agent's id for the conversation.
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    let pane = &saved["spaces"][0]["root"];
    assert_eq!(pane["agent"], serde_json::json!(agent));
    let conversation = saved_conversation(&state_file).expect("the pane saved its conversation");
    assert_eq!(conversation.len(), 36, "{pane}");
    drop(ws);
    first_daemon.abort();
    between();
    let (url, _, _) = start_daemon_with(command, Some(state_file)).await;
    (url, agent, conversation)
}

/// Send `text` to `agent` and return its reply once the turn ends. The transcript is read as a
/// client reads it: one sent again, as a restored conversation is once it loads, replaces it, and
/// a turn that ended inside it has no live events to follow.
async fn reply(ws: &mut Ws, agent: &str, text: &str) -> String {
    send(
        ws,
        ClientMsg::AgentSend {
            req: Some(300),
            agent: agent.into(),
            text: text.into(),
        },
    )
    .await;
    let mut turn = None;
    let mut transcript = Vec::new();
    loop {
        match recv(ws).await {
            ServerMsg::AgentQueued {
                req: 300, turn: t, ..
            } => turn = Some(t),
            ServerMsg::AgentAttached {
                agent: s, events, ..
            } if s == agent => transcript = events.into_iter().map(|e| e.event).collect(),
            ServerMsg::Agent { agent: s, event } if s == agent => transcript.push(event.event),
            ServerMsg::Error {
                req: Some(300),
                message,
                ..
            } => panic!("{message}"),
            _ => {}
        }
        if let Some(reply) = turn.and_then(|turn| ended_reply(&transcript, turn)) {
            return reply;
        }
    }
}

/// The text of `turn` in `transcript`, once it has ended.
fn ended_reply(transcript: &[AgentEvent], turn: u64) -> Option<String> {
    let end = transcript
        .iter()
        .position(|e| matches!(e, AgentEvent::TurnEnd { turn: t, .. } if *t == turn))?;
    let start = transcript[..end]
        .iter()
        .rposition(|e| matches!(e, AgentEvent::TurnStart { turn: t } if *t == turn))?;
    let chunks = transcript[start..end].iter().filter_map(|e| match e {
        AgentEvent::Text { text } => Some(text.as_str()),
        _ => None,
    });
    Some(chunks.collect())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restored_agent_pane_resumes_its_conversation() {
    let dir = Scratch::new("resume");
    let (url, agent, _) =
        restart_with_an_agent(env!("CARGO_BIN_EXE_wheel-fake-agent"), &dir.0, || {}).await;

    // The agent resumed the conversation, and its transcript is the agent's, as whole turns.
    let mut ws = connect(&url).await;
    let events = transcript_when(&mut ws, &agent, |events| events.len() >= 4).await;
    assert_eq!(
        events,
        [
            AgentEvent::User {
                turn: 1,
                text: "first task".into()
            },
            AgentEvent::TurnStart { turn: 1 },
            AgentEvent::Text {
                text: "echo: first task".into()
            },
            AgentEvent::TurnEnd {
                turn: 1,
                stop_reason: "end_turn".into()
            },
        ],
        "{events:?}"
    );
    // The transcript is read with no times, so none is invented.
    let replayed = attach_stamped(&mut ws, &agent, 399).await;
    assert!(
        replayed.len() >= 4 && replayed.iter().all(|e| e.at.is_none()),
        "{replayed:?}"
    );
    // The conversation carries on, numbered after the resumed turn.
    let text = reply(&mut ws, &agent, "after restart").await;
    assert_eq!(text, "echo: after restart");
    let events = attach(&mut ws, &agent, 400).await;
    assert!(
        events.contains(&AgentEvent::TurnStart { turn: 2 }),
        "{events:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restore_starts_one_agent_in_a_conversation_two_panes_name() {
    let dir = Scratch::new("one-holder");
    let state_file = dir.0.join("spaces.json");
    // A hand-edited layout gives a second pane the first pane's conversation.
    let (url, agent, _) = restart_with_an_agent(env!("CARGO_BIN_EXE_wheel-fake-agent"), &dir.0, || {
        let mut saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
        let pane = saved["spaces"][0]["root"].clone();
        let mut copy = pane.clone();
        copy["id"] = serde_json::json!("p-copy");
        copy["agent"] = serde_json::json!("w-copy");
        saved["spaces"][0]["root"] = serde_json::json!({"node": "split", "id": "x-copy", "axis": "horizontal", "ratio": 0.5, "a": pane, "b": copy});
        std::fs::write(&state_file, serde_json::to_vec(&saved).unwrap()).unwrap();
    })
    .await;
    let mut ws = connect(&url).await;
    // The first pane's agent resumes the conversation; the second is refused (kept, never
    // ready), so one transcript has one writer.
    transcript_when(&mut ws, &agent, |events| events.len() >= 4).await;
    let waited = agent_wait(&mut ws, "p-copy", 2.0, 500).await;
    assert!(
        !matches!(waited, ServerMsg::AgentWaited { ready: true, .. }),
        "the second pane started an agent in the same conversation: {waited:?}"
    );
}

/// How many of `events` are the message a restore sends an agent whose turn it ended.
fn told_turn_ended(events: &[AgentEvent]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, AgentEvent::User { text, .. } if text.starts_with("wheeld restarted at ")))
        .count()
}

/// The panes the layout file at `state_file` names as in a turn.
fn saved_mid_turn(state_file: &std::path::Path) -> Vec<String> {
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(state_file).unwrap()).unwrap();
    serde_json::from_value(saved["mid_turn"].clone()).unwrap_or_default()
}

/// Wait until the layout file at `state_file` names exactly `panes` as in a turn.
async fn saved_mid_turn_when(state_file: &std::path::Path, panes: &[&str]) {
    let deadline = std::time::Instant::now() + common::HANG;
    loop {
        let saved = saved_mid_turn(state_file);
        if saved == panes {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "the layout names {saved:?} in a turn, not {panes:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_in_a_turn_when_wheeld_stops_is_told_once_that_the_turn_ended() {
    let dir = Scratch::new("mid-turn");
    let fake = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let state_file = dir.0.join("spaces.json");
    let (url, _, first) = start_daemon_with(fake, Some(state_file.clone())).await;
    let (busy_pane, busy) = agent_pane(&url, Some("first task")).await;
    let (_, idle) = agent_pane(&url, Some("first task")).await;
    // A turn that waits on a permission has not ended; the file says so as soon as it starts,
    // so a wheeld that dies without its stop's save still has it.
    let mut ws = connect(&url).await;
    send(
        &mut ws,
        ClientMsg::AgentSend {
            req: Some(2),
            agent: busy.clone(),
            text: "needs permission".into(),
        },
    )
    .await;
    while !matches!(recv(&mut ws).await, ServerMsg::PermRequested { .. }) {}
    saved_mid_turn_when(&state_file, &[&busy_pane]).await;
    drop(ws);
    // As wheeld does on SIGTERM: the stop's save, then the agents end with the process.
    first.abort();
    assert_eq!(saved_mid_turn(&state_file), [busy_pane.as_str()]);

    let (url, _, second) = start_daemon_with(fake, Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    // The busy agent takes the message as its first new turn, and runs it.
    let events = transcript_when(&mut ws, &busy, |events| {
        told_turn_ended(events) == 1
            && matches!(events.last(), Some(AgentEvent::TurnEnd { .. }))
    })
    .await;
    let told = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::User { text, .. } if text.starts_with("wheeld restarted at ") => Some(text.clone()),
            _ => None,
        })
        .unwrap();
    assert!(
        told.contains(" UTC. The turn you were in ended when it stopped, and every process you ran stopped with it."),
        "{told}"
    );
    // The idle agent resumed its conversation and was told nothing.
    let events = transcript_when(&mut ws, &idle, |events| events.len() >= 4).await;
    assert_eq!(told_turn_ended(&events), 0, "{events:?}");
    // That turn ended, so the next stop names no pane, and the next start tells nobody again.
    saved_mid_turn_when(&state_file, &[]).await;
    drop(ws);
    second.abort();

    let (url, _, _) = start_daemon_with(fake, Some(state_file.clone())).await;
    let mut ws = connect(&url).await;
    let events = transcript_when(&mut ws, &busy, |events| told_turn_ended(events) >= 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let events_later = attach(&mut ws, &busy, 900).await;
    assert_eq!(told_turn_ended(&events_later), 1, "{events_later:?}");
    assert_eq!(events_later.len(), events.len(), "{events_later:?}");
}

/// What the harness had written of the conversation when wheeld stopped.
enum Stored {
    Nothing,
    AllButTheRunningMessage,
    All,
    AllAsACommand,
}

/// An agent with `earlier` finished turns, one running and a message queued behind it, through a
/// restart that finds `stored` in the agent's store: the messages the new wheeld runs, in order.
async fn messages_after_restart(name: &str, earlier: &[&str], stored: Stored) -> Vec<String> {
    let dir = Scratch::new(name);
    let fake = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let state_file = dir.0.join("spaces.json");
    let (url, _, first) = start_daemon_with(fake, Some(state_file.clone())).await;
    let (pane, agent) = agent_pane(&url, None).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 1).await;
    for text in earlier {
        agent_reply(&mut ws, &agent, text).await;
    }
    for (req, text) in [(2, "needs permission"), (3, "and after that")] {
        send(&mut ws, ClientMsg::AgentSend { req: Some(req), agent: agent.clone(), text: text.into() }).await;
        if req == 2 {
            while !matches!(recv(&mut ws).await, ServerMsg::PermRequested { .. }) {}
        } else {
            while !matches!(recv(&mut ws).await, ServerMsg::AgentQueued { .. }) {}
        }
    }
    saved_mid_turn_when(&state_file, &[&pane]).await;
    drop(ws);
    first.abort();

    let projects = dir.0.join("agent-home").join("projects");
    match stored {
        Stored::Nothing => std::fs::remove_dir_all(&projects).unwrap(),
        Stored::AllButTheRunningMessage => {
            for project in std::fs::read_dir(&projects).unwrap() {
                for file in std::fs::read_dir(project.unwrap().path()).unwrap() {
                    let file = file.unwrap().path();
                    let text = std::fs::read_to_string(&file).unwrap();
                    let kept: String = text.lines().take_while(|l| !l.contains("needs permission")).map(|l| format!("{l}\n")).collect();
                    std::fs::write(&file, kept).unwrap();
                }
            }
        }
        Stored::All => {}
        // As Claude Code records a slash command run with no arguments.
        Stored::AllAsACommand => {
            for project in std::fs::read_dir(&projects).unwrap() {
                for file in std::fs::read_dir(project.unwrap().path()).unwrap() {
                    let file = file.unwrap().path();
                    let text = std::fs::read_to_string(&file).unwrap();
                    let recorded = r"<command-message>needs-permission</command-message>\n<command-name>/needs-permission</command-name>";
                    std::fs::write(&file, text.replace("\"needs permission\"", &format!("\"{recorded}\""))).unwrap();
                }
            }
        }
    }

    let (url, _, _second) = start_daemon_with(fake, Some(state_file.clone())).await;
    // The queued message runs once the turns ahead of it have: allow what they ask, on a
    // connection of its own, so none is read past while the transcript is asked for.
    let mut perms = connect(&url).await;
    let allowing = tokio::spawn(async move {
        // One asked for before this connection is in the status, not on the stream.
        send(&mut perms, ClientMsg::Status { req: Some(899) }).await;
        loop {
            let asked = match recv(&mut perms).await {
                ServerMsg::PermRequested { perm } => vec![perm],
                ServerMsg::Status { perms, .. } => perms,
                _ => continue,
            };
            for perm in asked {
                send(&mut perms, ClientMsg::PermAnswer { req: None, id: perm.id, choice: "allow".into() }).await;
            }
        }
    });
    let mut ws = connect(&url).await;
    let deadline = std::time::Instant::now() + common::HANG;
    let mut req = 900;
    let events = loop {
        req += 1;
        let events = attach(&mut ws, &agent, req).await;
        if events.iter().any(|e| matches!(e, AgentEvent::Text { text } if text.contains("echo: and after that"))) {
            break events;
        }
        assert!(std::time::Instant::now() < deadline, "{events:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    allowing.abort();
    events
        .into_iter()
        .filter_map(|e| match e {
            AgentEvent::User { text, .. } if text.starts_with("wheeld restarted at ") => Some("turn ended".into()),
            AgentEvent::User { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_a_harness_never_saved_are_sent_again_after_a_restart() {
    let sent = messages_after_restart("never-saved", &[], Stored::Nothing).await;
    assert_eq!(sent, ["needs permission", "and after that"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_last_message_the_harness_did_not_save_is_sent_again() {
    let sent = messages_after_restart("last-unsaved", &["first task"], Stored::AllButTheRunningMessage).await;
    assert_eq!(sent, ["first task", "needs permission", "and after that"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_turn_is_told_it_ended_before_the_queued_message() {
    let sent = messages_after_restart("all-saved", &[], Stored::All).await;
    assert_eq!(sent, ["needs permission", "turn ended", "and after that"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_command_with_no_arguments_is_not_run_again() {
    let sent = messages_after_restart("saved-command", &[], Stored::AllAsACommand).await;
    let command = "<command-message>needs-permission</command-message>\n<command-name>/needs-permission</command-name>";
    assert_eq!(sent, [command, "turn ended", "and after that"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_load_that_fails_leaves_only_the_notice() {
    let dir = Scratch::new("failed-load");
    // The agent's store has lost this conversation.
    let store = dir.0.join("agent-home").join("projects");
    let (url, agent, _) =
        restart_with_an_agent(env!("CARGO_BIN_EXE_wheel-fake-agent"), &dir.0, || {
            std::fs::remove_dir_all(&store).unwrap()
        })
        .await;
    let mut ws = connect(&url).await;
    let (notice, events) = notice_when_up(&mut ws, &agent).await;
    assert_eq!(notice, wheel_proto::AGENT_NOT_REOPENED);
    assert_eq!(events, [], "the notice is never a transcript line");
    let text = reply(&mut ws, &agent, "hello again").await;
    assert_eq!(text, "echo: hello again");
}

/// A daemon with its state file in `dir`, beside the store its agents keep their conversations
/// in, and one agent pane ready; returns its url, that file's path and the agent's program name.
async fn agent_with_store(dir: &std::path::Path) -> (String, std::path::PathBuf, String) {
    let state_file = dir.join("spaces.json");
    let (url, _, _) = start_daemon_with(
        env!("CARGO_BIN_EXE_wheel-fake-agent"),
        Some(state_file.clone()),
    )
    .await;
    let agent = ready_agent(&url).await;
    (url, state_file, agent)
}

/// Send `agent` `text` and assert on its whole reply: the echo.
async fn agent_reply(ws: &mut Ws, agent: &str, text: &str) {
    assert_eq!(reply(ws, agent, text).await, format!("echo: {text}"));
}

/// The conversations `agent`'s agent keeps for its directory.
async fn conversations_of(
    ws: &mut Ws,
    agent: &str,
    req: u64,
) -> Vec<wheel_proto::ConversationInfo> {
    send(
        ws,
        ClientMsg::AgentConversationLs {
            req: Some(req),
            agent: agent.into(),
            limit: None,
            before: None,
            before_id: None,
        },
    )
    .await;
    loop {
        match recv(ws).await {
            ServerMsg::Conversations {
                req: r,
                conversations,
                ..
            } if r == req => return conversations,
            ServerMsg::Error {
                req: Some(r),
                message,
                ..
            } if r == req => panic!("conversation ls: {message}"),
            _ => {}
        }
    }
}

/// Put `agent` in a fresh conversation, or in the one `load` names; the agent's id for it, or
/// why it refused.
async fn switch_of(
    ws: &mut Ws,
    agent: &str,
    req: u64,
    load: Option<&str>,
) -> Result<String, String> {
    let msg = match load {
        Some(id) => ClientMsg::AgentConversationResume {
            req: Some(req),
            agent: agent.into(),
            id: id.into(),
        },
        None => ClientMsg::AgentConversationNew {
            req: Some(req),
            agent: agent.into(),
        },
    };
    send(ws, msg).await;
    loop {
        match recv(ws).await {
            ServerMsg::Conversation { req: r, id, .. } if r == req => return Ok(id),
            ServerMsg::Error {
                req: Some(r),
                message,
                ..
            } if r == req => return Err(message),
            _ => {}
        }
    }
}

/// The conversation id the first space's agent pane saved, as the state file holds it.
fn saved_conversation(state_file: &std::path::Path) -> Option<String> {
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(state_file).unwrap()).unwrap();
    saved["spaces"][0]["root"]["conversation"]
        .as_str()
        .map(ToString::to_string)
}

/// The conversation id the pane saves once it lets go of `old`, waiting up to five seconds.
async fn saved_in_place_of(state_file: &std::path::Path, old: &str) -> Option<String> {
    let mut now = saved_conversation(state_file);
    for _ in common::until_hung() {
        if now.as_deref() != Some(old) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        now = saved_conversation(state_file);
    }
    now
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_lists_its_conversations_and_a_new_one_resets_every_clients_transcript() {
    let dir = Scratch::new("agent-store-agents");
    let (url, state_file, agent) = agent_with_store(&dir.0).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 499).await;
    agent_reply(&mut ws, &agent, "hello").await;

    // The agent's store holds the conversation the pane is in, and the listing flags it.
    let first = saved_conversation(&state_file).expect("the pane saved its conversation");
    let listed = conversations_of(&mut ws, &agent, 500).await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].id, first);
    assert!(listed[0].current, "{listed:?}");
    assert_eq!(listed[0].title.as_deref(), Some("hello"));
    let tmp = std::fs::canonicalize("/tmp").unwrap();
    assert_eq!(listed[0].cwd, tmp.to_string_lossy(), "a space holds its folder resolved");
    assert!(
        listed[0]
            .updated_at
            .as_deref()
            .is_some_and(|t| t.starts_with("20") && t.contains('T') && t.ends_with('Z')),
        "{listed:?}"
    );

    // A second client is watching the conversation the new one replaces.
    let mut watcher = connect(&url).await;
    let events = attach(&mut watcher, &agent, 501).await;
    assert!(
        events.contains(&AgentEvent::User {
            turn: 1,
            text: "hello".into()
        }),
        "{events:?}"
    );

    let second = switch_of(&mut ws, &agent, 502, None)
        .await
        .expect("a new conversation");
    assert_ne!(second, first);
    // The agent has not written an empty conversation out, so its id is not saved yet.
    assert_eq!(saved_conversation(&state_file), None);

    // The watcher is sent the new transcript without asking: an empty one.
    loop {
        if let ServerMsg::AgentAttached {
            req: None, events, ..
        } = recv(&mut watcher).await
        {
            assert!(events.is_empty(), "{events:?}");
            break;
        }
    }
    assert!(attach(&mut ws, &agent, 503).await.is_empty());

    // The agent works in the new conversation, and both are listed, newest first.
    agent_reply(&mut ws, &agent, "second").await;
    assert_eq!(saved_conversation(&state_file), Some(second.clone()));
    let listed = conversations_of(&mut ws, &agent, 504).await;
    let ids: Vec<&str> = listed.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, [second.as_str(), first.as_str()], "{listed:?}");
    assert_eq!(listed.iter().filter(|c| c.current).count(), 1, "{listed:?}");
    assert!(listed[0].current, "{listed:?}");
}

/// The conversations the first space's agent pane has shown, as the state file holds them.
fn saved_visited(state_file: &std::path::Path) -> Vec<String> {
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(state_file).unwrap()).unwrap();
    saved["spaces"][0]["root"]["visited"]
        .as_array()
        .map(|ids| ids.iter().filter_map(|id| id.as_str().map(ToString::to_string)).collect())
        .unwrap_or_default()
}

/// Read past conversation `id` of `agent`'s store: its events, or None when it is not there.
async fn history_of(ws: &mut Ws, agent: &str, req: u64, id: &str) -> Option<Vec<AgentEvent>> {
    send(
        ws,
        ClientMsg::AgentConversationHistory {
            req: Some(req),
            agent: agent.into(),
            id: id.into(),
        },
    )
    .await;
    loop {
        match recv(ws).await {
            ServerMsg::ConversationHistory { req: r, found, events, .. } if r == req => {
                return found.then(|| events.into_iter().map(|e| e.event).collect());
            }
            ServerMsg::Error {
                req: Some(r),
                message,
                ..
            } if r == req => panic!("conversation history: {message}"),
            _ => {}
        }
    }
}

/// A pane keeps the conversations it has shown in the order it last showed each, saved with it,
/// and any of them can be read back without loading it.
#[tokio::test(flavor = "multi_thread")]
async fn a_pane_keeps_its_visited_conversations_in_order_and_reads_a_past_one() {
    let dir = Scratch::new("agent-visited");
    let (url, state_file, agent) = agent_with_store(&dir.0).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 900).await;
    agent_reply(&mut ws, &agent, "hello").await;
    let first = saved_conversation(&state_file).expect("the pane saved its conversation");
    assert_eq!(saved_visited(&state_file), [first.as_str()]);

    let second = switch_of(&mut ws, &agent, 901, None).await.expect("a new conversation");
    agent_reply(&mut ws, &agent, "second").await;
    assert_eq!(saved_visited(&state_file), [first.clone(), second.clone()]);

    // Going back to the first moves it to the end; it is never listed twice.
    switch_of(&mut ws, &agent, 902, Some(&first)).await.expect("the first again");
    agent_reply(&mut ws, &agent, "again").await;
    assert_eq!(saved_visited(&state_file), [second.clone(), first.clone()]);

    // The second is read whole while the agent stays in the first, its turns numbered from 1.
    let events = history_of(&mut ws, &agent, 903, &second).await.expect("the store holds it");
    assert!(events.contains(&AgentEvent::User { turn: 1, text: "second".into() }), "{events:?}");
    assert!(!events.iter().any(|e| matches!(e, AgentEvent::User { text, .. } if text == "hello")), "{events:?}");
    assert_eq!(history_of(&mut ws, &agent, 904, "not-a-conversation").await, None);
    // An id is a file name in the agent's project folder, never a path out of it.
    let elsewhere = format!("../{}/{second}", "other-project");
    assert_eq!(history_of(&mut ws, &agent, 905, &elsewhere).await, None);
}

/// `agent new` and `agents` take an agent pane's id as well as an agent name, as every
/// other agent verb does.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_conversation_and_the_listing_accept_an_agent_panes_id() {
    let dir = Scratch::new("agent-store-pane-id");
    let state_file = dir.0.join("spaces.json");
    let (url, _, _) = start_daemon_with(
        env!("CARGO_BIN_EXE_wheel-fake-agent"),
        Some(state_file.clone()),
    )
    .await;
    let (pane, agent) = agent_pane(&url, None).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 600).await;
    agent_reply(&mut ws, &agent, "hello").await;
    let first = saved_conversation(&state_file).expect("the pane saved its conversation");

    let listed = conversations_of(&mut ws, &pane, 601).await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].id, first);

    let second = switch_of(&mut ws, &pane, 602, None)
        .await
        .expect("a new conversation through the pane id");
    assert_ne!(second, first);
}

/// A conversation cannot change under a turn: the message was written for the conversation on
/// screen, and the agent is mid-prompt in it. Both verbs refuse until the turn is over.
#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_cannot_change_while_the_agent_is_working() {
    let dir = Scratch::new("agent-busy-switch");
    let (url, state_file, agent) = agent_with_store(&dir.0).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 799).await;
    assert_eq!(saved_conversation(&state_file), None);

    // A turn that stops on a permission request keeps the agent busy until it is answered.
    send(
        &mut ws,
        ClientMsg::AgentSend {
            req: Some(800),
            agent: agent.clone(),
            text: "needs permission".into(),
        },
    )
    .await;
    let perm = next_perm(&mut ws).await;
    assert_eq!(perm.agent, agent);
    let before = saved_conversation(&state_file);
    assert!(before.is_some(), "the first prompt saves the conversation");

    for (req, load) in [(801, None), (802, Some("fake-nothing"))] {
        let refused = switch_of(&mut ws, &agent, req, load)
            .await
            .expect_err("a switch while the agent is working");
        assert!(refused.contains("cancel its turn first"), "{refused}");
    }
    assert_eq!(saved_conversation(&state_file), before);

    // Once the turn is over the same verb works.
    send(
        &mut ws,
        ClientMsg::PermAnswer {
            req: None,
            id: perm.id,
            choice: "allow".into(),
        },
    )
    .await;
    transcript_when(&mut ws, &agent, |events| {
        events.iter().any(
            |e| matches!(e, AgentEvent::TurnEnd { stop_reason, .. } if stop_reason == "end_turn"),
        )
    })
    .await;
    let opened = switch_of(&mut ws, &agent, 803, None)
        .await
        .expect("a new conversation");
    assert_ne!(Some(opened), before);
    assert_eq!(saved_conversation(&state_file), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_agent_resuming_the_conversation_another_is_in_is_refused() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let first = ready_agent(&url).await;
    let second = ready_agent(&url).await;
    attach(&mut ws, &first, 700).await;
    agent_reply(&mut ws, &first, "hello").await;
    let listed = conversations_of(&mut ws, &first, 701).await;
    let held = listed.iter().find(|c| c.current).expect("the first agent is in a conversation").id.clone();
    let refused = switch_of(&mut ws, &second, 702, Some(&held))
        .await
        .expect_err("two agents writing one transcript would fork it");
    assert!(refused.contains(&first) && refused.contains("already in that conversation"), "{refused}");
    // The second agent stays where it was, and the first keeps its conversation.
    let second_listed = conversations_of(&mut ws, &second, 703).await;
    assert!(!second_listed.iter().any(|c| c.current && c.id == held), "{second_listed:?}");
    agent_reply(&mut ws, &first, "still mine").await;
}

/// The conversations `agent` lists after one turn: one current entry in the space's folder.
async fn listed_after_a_turn(url: &str, agent: &str) -> Vec<wheel_proto::ConversationInfo> {
    let mut ws = connect(url).await;
    attach(&mut ws, agent, 710).await;
    assert!(reply(&mut ws, agent, "list me").await.contains("echo: list me"));
    let listed = conversations_of(&mut ws, agent, 711).await;
    let tmp = std::fs::canonicalize("/tmp").unwrap();
    let current: Vec<_> = listed.iter().filter(|c| c.current).collect();
    assert_eq!(current.len(), 1, "{listed:?}");
    assert_eq!(current[0].cwd, tmp.to_string_lossy(), "{listed:?}");
    listed
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_agent_lists_the_conversations_codex_keeps_for_its_folder() {
    let url = start_daemon().await;
    let agent = codex_agent(&url).await;
    listed_after_a_turn(&url, &agent).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pi_agent_lists_the_conversations_pi_keeps_for_its_folder() {
    let url = start_daemon().await;
    let agent = pi_agent(&url).await;
    let listed = listed_after_a_turn(&url, &agent).await;
    let current = listed.iter().find(|c| c.current).unwrap();
    assert_eq!(current.title.as_deref(), Some("list me"), "{listed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn resuming_a_past_conversation_replays_it_and_an_unknown_id_changes_nothing() {
    let dir = Scratch::new("agent-store-resume");
    let (url, state_file, agent) = agent_with_store(&dir.0).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 599).await;
    agent_reply(&mut ws, &agent, "hello").await;
    let first = saved_conversation(&state_file).expect("the pane saved its conversation");
    let second = switch_of(&mut ws, &agent, 600, None)
        .await
        .expect("a new conversation");

    // An id the agent has no conversation for leaves the pane in the one it is in.
    let refused = switch_of(&mut ws, &agent, 601, Some("fake-nothing"))
        .await
        .expect_err("an unknown conversation");
    assert!(refused.contains("fake-nothing"), "{refused}");
    assert_eq!(saved_conversation(&state_file), None);
    agent_reply(&mut ws, &agent, "still here").await;
    assert_eq!(saved_conversation(&state_file), Some(second.clone()));

    // Reopening the first conversation makes its history the transcript.
    assert_eq!(
        switch_of(&mut ws, &agent, 602, Some(&first)).await,
        Ok(first.clone())
    );
    assert_eq!(saved_conversation(&state_file), Some(first.clone()));
    let events = attach(&mut ws, &agent, 603).await;
    let user: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::User { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(user, ["hello"], "{events:?}");
    assert!(
        events.contains(&AgentEvent::Text {
            text: "echo: hello".into()
        }),
        "{events:?}"
    );
    // The reopened conversation carries on, and the listing flags it rather than the one left.
    agent_reply(&mut ws, &agent, "again").await;
    let listed = conversations_of(&mut ws, &agent, 604).await;
    let current: Vec<&str> = listed
        .iter()
        .filter(|c| c.current)
        .map(|c| c.id.as_str())
        .collect();
    assert_eq!(current, [first.as_str()], "{listed:?}");
}

/// The next permission request `agent` raises, skipping others'.
async fn perm_from(ws: &mut Ws, agent: &str) -> wheel_proto::PermInfo {
    loop {
        let perm = next_perm(ws).await;
        if perm.agent == agent {
            return perm;
        }
    }
}

/// Send `agent_wait` for `target` and return the reply: `agent_waited` or an error.
async fn agent_wait(ws: &mut Ws, target: &str, secs: f64, req: u64) -> ServerMsg {
    send(
        ws,
        ClientMsg::AgentWait {
            req: Some(req),
            agent: target.into(),
            timeout_secs: secs,
        },
    )
    .await;
    loop {
        match recv(ws).await {
            reply @ ServerMsg::AgentWaited { req: r, .. } if r == req => return reply,
            reply @ ServerMsg::Error { req: Some(r), .. } if r == req => return reply,
            _ => {}
        }
    }
}

/// Send `agent_cancel` for `target` and return the reply: `ok` or an error.
async fn agent_cancel(ws: &mut Ws, target: &str, req: u64) -> ServerMsg {
    send(
        ws,
        ClientMsg::AgentCancel {
            req: Some(req),
            agent: target.into(),
        },
    )
    .await;
    loop {
        match recv(ws).await {
            reply @ ServerMsg::Ok { req: r } if r == req => return reply,
            reply @ ServerMsg::Error { req: Some(r), .. } if r == req => return reply,
            _ => {}
        }
    }
}

/// Queue `text` for `target` without waiting for the turn.
async fn queue(ws: &mut Ws, target: &str, text: &str, req: u64) {
    send(
        ws,
        ClientMsg::AgentSend {
            req: Some(req),
            agent: target.into(),
            text: text.into(),
        },
    )
    .await;
}

/// Send `msg` (its `req` is `req`) and return the reply: `ok`, `conversation` or an error.
async fn ok_or_error(ws: &mut Ws, msg: ClientMsg, req: u64) -> ServerMsg {
    send(ws, msg).await;
    loop {
        match recv(ws).await {
            reply @ ServerMsg::Ok { req: r } if r == req => return reply,
            reply @ ServerMsg::Conversation { req: r, .. } if r == req => return reply,
            reply @ ServerMsg::Error { req: Some(r), .. } if r == req => return reply,
            _ => {}
        }
    }
}

/// Send `msg` (an unsend of `turn`, its `req` is `req`) and read `ws` until both its reply and the
/// `retract` event of `turn` have arrived, in whichever order; returns the reply.
async fn unsend_and_retract(ws: &mut Ws, msg: ClientMsg, req: u64, turn: u64) -> ServerMsg {
    send(ws, msg).await;
    let (mut reply, mut retracted) = (None, false);
    while reply.is_none() || !retracted {
        match recv(ws).await {
            r @ ServerMsg::Ok { req: x } if x == req => reply = Some(r),
            r @ ServerMsg::Error { req: Some(x), .. } if x == req => return r,
            ServerMsg::Agent {
                event: StampedEvent {
                    event: AgentEvent::Retract { turn: t },
                    ..
                },
                ..
            } if t == turn => retracted = true,
            _ => {}
        }
    }
    reply.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_is_taken_back_from_the_queue_or_before_the_agent_answers_it() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let (pane, agent) = agent_pane(&url, None).await;
    let unsend = |turn, req| ClientMsg::AgentUnsend {
        req: Some(req),
        agent: agent.clone(),
        turn,
    };
    // Sent and taken back before the fake agent's first event: nothing of it stays.
    let events = attach(&mut ws, &agent, 1).await;
    assert!(events.is_empty(), "{events:?}");
    queue(&mut ws, &agent, "hold first 20000 work slowly 30", 2).await;
    let reply = unsend_and_retract(&mut ws, unsend(1, 3), 3, 1).await;
    assert_eq!(reply, ServerMsg::Ok { req: 3 });
    let waited = agent_wait(&mut ws, &pane, common::HANG.as_secs_f64(), 4).await;
    assert!(
        matches!(waited, ServerMsg::AgentWaited { ready: true, .. }),
        "{waited:?}"
    );
    let events = attach(&mut ws, &agent, 5).await;
    assert!(events.is_empty(), "no turn ran: {events:?}");

    // One running, three queued behind it.
    queue(&mut ws, &agent, "work slowly 30", 6).await;
    loop {
        if let ServerMsg::Agent {
            event: StampedEvent {
                event: AgentEvent::Thought { .. },
                ..
            },
            ..
        } = recv(&mut ws).await
        {
            break;
        }
    }
    for (i, text) in ["one", "two", "three"].iter().enumerate() {
        queue(&mut ws, &agent, text, 10 + i as u64).await;
    }
    // Turns 3, 4 and 5 are queued. Removing the first leaves the other two, in order.
    let reply = ok_or_error(&mut ws, unsend(3, 20), 20).await;
    assert_eq!(reply, ServerMsg::Ok { req: 20 });
    let shown = attach(&mut ws, &agent, 21).await;
    let queued: Vec<u64> = shown
        .iter()
        .filter_map(|e| match e {
            AgentEvent::User { turn, .. } => Some(*turn),
            _ => None,
        })
        .collect();
    assert_eq!(queued, [2, 4, 5]);
    // The running turn has answered: taking it back is refused.
    let refused = ok_or_error(&mut ws, unsend(2, 22), 22).await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if message.contains("no unanswered message")),
        "{refused:?}"
    );
    let clear = ClientMsg::AgentClearQueue {
        req: Some(23),
        agent: agent.clone(),
    };
    assert_eq!(ok_or_error(&mut ws, clear, 23).await, ServerMsg::Ok { req: 23 });
    let shown = attach(&mut ws, &agent, 24).await;
    let users = shown
        .iter()
        .filter(|e| matches!(e, AgentEvent::User { .. }))
        .count();
    assert_eq!(users, 1, "only the running message remains: {shown:?}");
    // Esc stops the running turn only; with nothing running a cancel is an error again.
    let stopped = agent_cancel(&mut ws, &agent, 25).await;
    assert_eq!(stopped, ServerMsg::Ok { req: 25 });
    let waited = agent_wait(&mut ws, &pane, common::HANG.as_secs_f64(), 26).await;
    assert!(
        matches!(waited, ServerMsg::AgentWaited { ready: true, .. }),
        "{waited:?}"
    );
}

/// Read agent events from `ws` until the turn ends of every turn in `turns` have arrived; returns
/// every event read, in order.
async fn events_until_ended(ws: &mut Ws, turns: &[u64]) -> Vec<AgentEvent> {
    let (mut seen, mut ended) = (Vec::new(), Vec::new());
    while !turns.iter().all(|t| ended.contains(t)) {
        if let ServerMsg::Agent { event, .. } = recv(ws).await {
            if let AgentEvent::TurnEnd { turn, .. } = &event.event {
                ended.push(*turn);
            }
            seen.push(event.event);
        }
    }
    seen
}

/// Wait for the first thought of the turn running, so a message sent next arrives mid-turn.
async fn until_thinking(ws: &mut Ws) {
    loop {
        if let ServerMsg::Agent {
            event: StampedEvent {
                event: AgentEvent::Thought { .. },
                ..
            },
            ..
        } = recv(ws).await
        {
            break;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_sent_during_a_turn_goes_to_the_agent_and_joins_that_turn() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let (pane, agent) = agent_pane(&url, None).await;
    attach(&mut ws, &agent, 1).await;
    queue(&mut ws, &agent, "work slowly 3", 2).await;
    until_thinking(&mut ws).await;
    queue(&mut ws, &agent, "two", 3).await;
    // The agent takes the message in after the step it is on: it starts under its own turn id
    // inside the running turn, and both turns end together.
    let events = events_until_ended(&mut ws, &[1, 2]).await;
    let position = |wanted: &AgentEvent| events.iter().position(|e| e == wanted);
    let start = position(&AgentEvent::TurnStart { turn: 2 }).expect("turn 2 started");
    let reply = events
        .iter()
        .position(|e| matches!(e, AgentEvent::Text { text } if text.contains("echo: two")))
        .expect("the agent answered the second message");
    assert!(start < reply, "{events:?}");
    let ends = events
        .iter()
        .filter(|e| matches!(e, AgentEvent::TurnEnd { .. }))
        .count();
    assert_eq!(ends, 2, "{events:?}");
    let waited = agent_wait(&mut ws, &pane, common::HANG.as_secs_f64(), 4).await;
    assert!(
        matches!(waited, ServerMsg::AgentWaited { ready: true, .. }),
        "{waited:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_the_agent_drops_unread_runs_after_the_turn_instead_of_stalling_the_agent() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let (pane, agent) = agent_pane(&url, None).await;
    attach(&mut ws, &agent, 1).await;
    queue(&mut ws, &agent, "work slowly 3", 2).await;
    until_thinking(&mut ws).await;
    // Steered into the turn, then dropped by the agent with no echo: it goes back to the queue
    // and runs as its own turn once this one ends.
    queue(&mut ws, &agent, "dropped by the agent", 3).await;
    let events = events_until_ended(&mut ws, &[1, 2]).await;
    let first_end = events
        .iter()
        .position(|e| matches!(e, AgentEvent::TurnEnd { turn: 1, .. }))
        .expect("turn 1 ended");
    let start = events
        .iter()
        .position(|e| e == &AgentEvent::TurnStart { turn: 2 })
        .expect("turn 2 started");
    assert!(first_end < start, "the dropped message ran after the turn, not inside it: {events:?}");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Text { text } if text.contains("echo: dropped by the agent"))),
        "{events:?}"
    );
    let waited = agent_wait(&mut ws, &pane, common::HANG.as_secs_f64(), 4).await;
    assert!(
        matches!(waited, ServerMsg::AgentWaited { ready: true, .. }),
        "{waited:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_message_sent_now_interrupts_the_turn_and_runs_first() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let (pane, agent) = agent_pane(&url, None).await;
    let send_now = |turn, req| ClientMsg::AgentSendNow {
        req: Some(req),
        agent: agent.clone(),
        turn,
    };
    attach(&mut ws, &agent, 1).await;
    // Nothing is queued: refused.
    let refused = ok_or_error(&mut ws, send_now(1, 2), 2).await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if message.contains("no queued message")),
        "{refused:?}"
    );
    queue(&mut ws, &agent, "work slowly 3000", 3).await;
    until_thinking(&mut ws).await;
    queue(&mut ws, &agent, "two", 4).await;
    assert_eq!(ok_or_error(&mut ws, send_now(2, 5), 5).await, ServerMsg::Ok { req: 5 });
    let events = events_until_ended(&mut ws, &[1, 2]).await;
    let stopped = events.iter().any(
        |e| matches!(e, AgentEvent::TurnEnd { turn: 1, stop_reason } if stop_reason == "cancelled"),
    );
    assert!(stopped, "turn 1 was interrupted: {events:?}");
    let reply = events
        .iter()
        .any(|e| matches!(e, AgentEvent::Text { text } if text.contains("echo: two")));
    assert!(reply, "turn 2 ran: {events:?}");
    let waited = agent_wait(&mut ws, &pane, common::HANG.as_secs_f64(), 6).await;
    assert!(
        matches!(waited, ServerMsg::AgentWaited { ready: true, .. }),
        "{waited:?}"
    );
}

/// Wait for turn `turn` to start, so a message sent next arrives mid-turn.
async fn until_turn_start(ws: &mut Ws, turn: u64) {
    loop {
        if let ServerMsg::Agent {
            event: StampedEvent {
                event: AgentEvent::TurnStart { turn: t },
                ..
            },
            ..
        } = recv(ws).await
        {
            if t == turn {
                break;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_sent_during_a_pi_turn_joins_it_and_can_be_sent_now() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = pi_agent(&url).await;
    attach(&mut ws, &agent, 1).await;
    // Steered into the running turn: pi takes it in after its tool call and both end together.
    queue(&mut ws, &agent, "work slowly 3", 2).await;
    until_turn_start(&mut ws, 1).await;
    queue(&mut ws, &agent, "two", 3).await;
    let events = events_until_ended(&mut ws, &[1, 2]).await;
    let start = events.iter().position(|e| *e == AgentEvent::TurnStart { turn: 2 });
    let echo = events
        .iter()
        .position(|e| matches!(e, AgentEvent::Text { text } if text.contains("echo: two")));
    assert!(start.is_some() && echo.is_some() && start < echo, "{events:?}");
    // Sent now: pi's queue is emptied, the turn aborted, and the message runs as a turn of its own.
    queue(&mut ws, &agent, "work slowly 30", 4).await;
    until_turn_start(&mut ws, 3).await;
    queue(&mut ws, &agent, "three", 5).await;
    let now = ClientMsg::AgentSendNow {
        req: Some(6),
        agent: agent.clone(),
        turn: 4,
    };
    assert_eq!(ok_or_error(&mut ws, now, 6).await, ServerMsg::Ok { req: 6 });
    let events = events_until_ended(&mut ws, &[3, 4]).await;
    assert!(
        events.iter().any(|e| matches!(e, AgentEvent::TurnEnd { turn: 3, stop_reason } if stop_reason == "cancelled")),
        "{events:?}"
    );
    assert!(
        events.iter().any(|e| matches!(e, AgentEvent::Text { text } if text.contains("echo: three"))),
        "{events:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_message_waits_in_the_queue_until_sent_now_and_is_then_steered_into_the_turn() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let (_, pane) = space(&url, "/tmp").await;
    let agent = start_agent_as(&url, &pane, None, Some("codex")).await;
    attach(&mut ws, &agent, 1).await;
    queue(&mut ws, &agent, "work slowly", 2).await;
    until_turn_start(&mut ws, 1).await;
    queue(&mut ws, &agent, "two", 3).await;
    // Codex cannot give a steered message back, so this one is not handed over yet: it stays queued
    // where Remove and Edit work.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let shown = attach(&mut ws, &agent, 4).await;
    assert!(
        !shown.contains(&AgentEvent::TurnStart { turn: 2 }),
        "turn 2 waits: {shown:?}"
    );
    let now = ClientMsg::AgentSendNow {
        req: Some(5),
        agent: agent.clone(),
        turn: 2,
    };
    assert_eq!(ok_or_error(&mut ws, now, 5).await, ServerMsg::Ok { req: 5 });
    let events = events_until_ended(&mut ws, &[1, 2]).await;
    assert!(events.contains(&AgentEvent::TurnStart { turn: 2 }), "{events:?}");
    let said: String = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(said.contains("echo: two"), "turn 1 took the message in: {said:?}");
    assert!(
        !events.iter().any(|e| matches!(e, AgentEvent::TurnEnd { stop_reason, .. } if stop_reason == "cancelled")),
        "nothing was interrupted: {events:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_option_is_refused_while_a_turn_runs_and_taken_once_it_ends() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = codex_agent(&url).await;
    attach(&mut ws, &agent, 1).await;
    let config = agent_config(&url, &agent).await;
    // The model and the effort ride on `turn/start`, so they are marked for the next turn; the
    // controls the chat can never change (approval policy, reviewer, sandbox) are not.
    let marked: Vec<&str> = config.iter().filter(|o| o.next_turn).map(|o| o.id.as_str()).collect();
    assert!(marked.contains(&"model") && marked.iter().all(|id| ["model", "effort"].contains(id)), "{config:?}");
    // The model is a control Codex lets a chat change; another of its choices is the value to set.
    let model = |config: &[ConfigOption]| match &config.iter().find(|o| o.id == "model").unwrap().kind {
        ConfigKind::Select { current, choices } => (current.clone(), choices.iter().map(|c| c.value.clone()).collect::<Vec<_>>()),
        other => panic!("{other:?}"),
    };
    let (before, choices) = model(&config);
    let other = choices.into_iter().find(|c| *c != before).expect("the stand-in offers a second model");
    queue(&mut ws, &agent, "permission", 2).await;
    perm_from(&mut ws, &agent).await;
    let set = |req: u64| ClientMsg::AgentConfigSet {
        req: Some(req),
        agent: agent.clone(),
        config: "model".into(),
        value: other.clone(),
    };
    match ok_or_error(&mut ws, set(3), 3).await {
        ServerMsg::Error { message, .. } => assert!(
            message.contains("is in a turn") && message.contains("Model") && message.contains("when the turn ends"),
            "{message}"
        ),
        other => panic!("a mid-turn set went through: {other:?}"),
    }
    assert_eq!(model(&agent_config(&url, &agent).await).0, before, "the refused value was not stored");
    let cancel = ClientMsg::AgentCancel { req: Some(4), agent: agent.clone() };
    assert_eq!(ok_or_error(&mut ws, cancel, 4).await, ServerMsg::Ok { req: 4 });
    events_until_ended(&mut ws, &[1]).await;
    assert_eq!(ok_or_error(&mut ws, set(5), 5).await, ServerMsg::Ok { req: 5 });
    assert_eq!(model(&agent_config(&url, &agent).await).0, other);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claude_option_changes_inside_a_running_turn() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let (_, pane) = space(&url, "/tmp").await;
    let agent = start_agent_as(&url, &pane, None, Some("claude")).await;
    attach(&mut ws, &agent, 1).await;
    // Claude takes `set_permission_mode` and `set_model` in the running turn.
    assert!(agent_config(&url, &agent).await.iter().all(|o| !o.next_turn));
    queue(&mut ws, &agent, "permission", 2).await;
    perm_from(&mut ws, &agent).await;
    let set = ClientMsg::AgentConfigSet {
        req: Some(3),
        agent: agent.clone(),
        config: "mode".into(),
        value: "plan".into(),
    };
    assert_eq!(ok_or_error(&mut ws, set, 3).await, ServerMsg::Ok { req: 3 });
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slash_clear_sent_to_a_codex_agent_starts_a_new_conversation_instead_of_a_turn() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = codex_agent(&url).await;
    attach(&mut ws, &agent, 1).await;
    agent_reply(&mut ws, &agent, "before the clear").await;
    let first = layout(&url).await["spaces"][0]["root"]["conversation"]
        .as_str()
        .map(ToString::to_string)
        .expect("the listing names the conversation");

    let reply = ok_or_error(
        &mut ws,
        ClientMsg::AgentSend {
            req: Some(2),
            agent: agent.clone(),
            text: "/clear".into(),
        },
        2,
    )
    .await;
    let ServerMsg::Conversation { id, .. } = reply else {
        panic!("a /clear to Codex is a new conversation, not a turn: {reply:?}");
    };
    assert_ne!(id, first);
    let events = attach(&mut ws, &agent, 3).await;
    assert!(
        !events.iter().any(|e| matches!(e, AgentEvent::User { text, .. } if text == "/clear")),
        "the transcript shows no /clear message: {events:?}"
    );
    assert!(
        !events.iter().any(|e| matches!(e, AgentEvent::User { .. } | AgentEvent::Text { .. })),
        "the transcript is empty: {events:?}"
    );
    let listed = layout(&url).await["spaces"][0]["root"]["conversation"]
        .as_str()
        .map(ToString::to_string);
    assert_eq!(listed.as_deref(), Some(id.as_str()));
}

#[tokio::test(flavor = "multi_thread")]
async fn send_now_interrupts_a_codex_turn_that_waits_on_a_permission() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = codex_agent(&url).await;
    attach(&mut ws, &agent, 1).await;
    queue(&mut ws, &agent, "permission", 2).await;
    perm_from(&mut ws, &agent).await;
    // The turn is stopped on the request, so a message steered into it would never be read.
    queue(&mut ws, &agent, "two", 3).await;
    let now = ClientMsg::AgentSendNow {
        req: Some(4),
        agent: agent.clone(),
        turn: 2,
    };
    assert_eq!(ok_or_error(&mut ws, now, 4).await, ServerMsg::Ok { req: 4 });
    let events = events_until_ended(&mut ws, &[1, 2]).await;
    assert!(
        events.iter().any(|e| matches!(e, AgentEvent::TurnEnd { turn: 1, stop_reason } if stop_reason == "cancelled")),
        "{events:?}"
    );
    let said: String = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(said.contains("echo: two"), "{said:?}");
}

/// A Codex turn running "hold first 1500 permission" with "two" steered into it (Send now while it
/// runs), then stopped on the permission request: real Codex discards a steered message its
/// interrupted turn never read.
async fn codex_steered_then_blocked(ws: &mut Ws, url: &str) -> String {
    let agent = codex_agent(url).await;
    attach(ws, &agent, 1).await;
    queue(ws, &agent, "hold first 1500 permission", 2).await;
    until_turn_start(ws, 1).await;
    queue(ws, &agent, "two", 3).await;
    let now = ClientMsg::AgentSendNow { req: Some(4), agent: agent.clone(), turn: 2 };
    assert_eq!(ok_or_error(ws, now, 4).await, ServerMsg::Ok { req: 4 });
    perm_from(ws, &agent).await;
    agent
}

fn said_in(events: &[AgentEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn send_now_on_a_steered_codex_message_whose_turn_waits_on_a_permission_runs_it_once() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = codex_steered_then_blocked(&mut ws, &url).await;
    let now = ClientMsg::AgentSendNow { req: Some(5), agent: agent.clone(), turn: 2 };
    assert_eq!(ok_or_error(&mut ws, now, 5).await, ServerMsg::Ok { req: 5 });
    let events = events_until_ended(&mut ws, &[1, 2]).await;
    assert!(
        events.iter().any(|e| matches!(e, AgentEvent::TurnEnd { turn: 1, stop_reason } if stop_reason == "cancelled")),
        "{events:?}"
    );
    assert_eq!(said_in(&events).matches("echo: two").count(), 1, "{events:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_turn_stopped_with_a_steered_message_unread_runs_it_next_instead_of_stalling() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = codex_agent(&url).await;
    attach(&mut ws, &agent, 1).await;
    queue(&mut ws, &agent, "think then hold", 2).await;
    // Its first thought means Codex has named the turn, so the steer below reaches it.
    until_thinking(&mut ws).await;
    queue(&mut ws, &agent, "two", 3).await;
    let now = ClientMsg::AgentSendNow { req: Some(4), agent: agent.clone(), turn: 2 };
    assert_eq!(ok_or_error(&mut ws, now, 4).await, ServerMsg::Ok { req: 4 });
    // Steered into the held turn, then the turn is stopped before it reads the message.
    let cancel = ClientMsg::AgentCancel { req: Some(5), agent: agent.clone() };
    assert_eq!(ok_or_error(&mut ws, cancel, 5).await, ServerMsg::Ok { req: 5 });
    let events = events_until_ended(&mut ws, &[1, 2]).await;
    assert_eq!(said_in(&events).matches("echo: two").count(), 1, "{events:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wait_on_an_agent_pane_reports_its_state_by_pane_id_or_agent_name() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let (pane, agent) = agent_pane(&url, None).await;
    queue(&mut ws, &pane, "needs permission", 1).await;
    let perm = perm_from(&mut ws, &agent).await;
    // Busy on a turn that waits for the person: the wait runs out and says what state it is in.
    let waited = agent_wait(&mut ws, &pane, 0.3, 2).await;
    assert!(
        matches!(
            &waited,
            ServerMsg::AgentWaited {
                ready: false,
                state: AgentState::Busy { .. },
                ..
            }
        ),
        "{waited:?}"
    );
    send(
        &mut ws,
        ClientMsg::PermAnswer {
            req: None,
            id: perm.id,
            choice: "allow".into(),
        },
    )
    .await;
    for (target, req) in [(&agent, 3), (&pane, 4)] {
        let waited = agent_wait(&mut ws, target, common::HANG.as_secs_f64(), req).await;
        let ServerMsg::AgentWaited {
            agent: s,
            pane: p,
            state,
            ready,
            ..
        } = waited
        else {
            panic!("{waited:?}")
        };
        assert_eq!(
            (s.as_str(), p.as_deref(), state, ready),
            (
                agent.as_str(),
                Some(pane.as_str()),
                AgentState::Ready,
                true
            )
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_stops_an_agent_panes_turn_and_an_idle_cancel_is_an_error() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let (pane, agent) = agent_pane(&url, None).await;
    let refused = agent_cancel(&mut ws, &pane, 1).await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if *message == format!("agent {agent} has no running turn to cancel")),
        "{refused:?}"
    );
    queue(&mut ws, &agent, "needs permission", 2).await;
    perm_from(&mut ws, &agent).await;
    let cancelled = agent_cancel(&mut ws, &agent, 3).await;
    assert_eq!(cancelled, ServerMsg::Ok { req: 3 });
    let waited = agent_wait(&mut ws, &pane, common::HANG.as_secs_f64(), 4).await;
    assert!(
        matches!(waited, ServerMsg::AgentWaited { ready: true, .. }),
        "{waited:?}"
    );
}

/// A transcript that is not in the store can never load, so the pane takes the new conversation's
/// id instead of trying the dead one on every start.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_pane_whose_saved_conversation_is_not_in_the_store_saves_the_new_one_and_says_so() {
    let dir = Scratch::new("agent-restart-lost");
    // The agents keep their conversations in the instance's Claude config directory.
    let store = dir.0.join("agent-home").join("projects");
    let command = env!("CARGO_BIN_EXE_wheel-fake-agent").to_string();
    let state_file = dir.0.join("spaces.json");
    let (url, agent, saved) = restart_with_an_agent(&command, &dir.0, || {
        std::fs::remove_dir_all(&store).unwrap();
    })
    .await;
    let mut ws = connect(&url).await;
    let (notice, events) = notice_when_up(&mut ws, &agent).await;
    assert_eq!(notice, wheel_proto::AGENT_NOT_REOPENED);
    assert_eq!(events, [], "the notice is never a transcript line");
    // The agent still works, in a new conversation, and the pane saves that one.
    assert_eq!(reply(&mut ws, &agent, "fresh").await, "echo: fresh");
    let mut now = saved_conversation(&state_file);
    for _ in common::until_hung() {
        if now.as_ref() != Some(&saved) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        now = saved_conversation(&state_file);
    }
    assert!(
        now.as_ref().is_some_and(|id| id != &saved),
        "the pane still holds the dead id {saved}: {now:?}"
    );
}

/// The data-loss guard: a transcript that is there but cannot be read may read next time, so a
/// load that fails on it must not overwrite the saved id.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_pane_whose_saved_conversation_will_not_read_keeps_the_saved_id_and_says_so() {
    use std::os::unix::fs::PermissionsExt;
    fn transcripts(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                transcripts(&path, found);
            } else if path.extension().is_some_and(|e| e == "jsonl") {
                found.push(path);
            }
        }
    }
    let dir = Scratch::new("agent-restart-unreadable");
    let store = dir.0.join("agent-home").join("projects");
    let command = env!("CARGO_BIN_EXE_wheel-fake-agent").to_string();
    let state_file = dir.0.join("spaces.json");
    let (url, agent, saved) = restart_with_an_agent(&command, &dir.0, || {
        let mut found = Vec::new();
        transcripts(&store, &mut found);
        assert!(!found.is_empty(), "the agent wrote no transcript");
        for path in found {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
    })
    .await;
    let mut ws = connect(&url).await;
    let (notice, events) = notice_when_up(&mut ws, &agent).await;
    assert_eq!(notice, wheel_proto::AGENT_NOT_REOPENED);
    assert_eq!(events, [], "the notice is never a transcript line");
    // The agent still works, in a new conversation, and the saved id stays untouched.
    assert_eq!(reply(&mut ws, &agent, "fresh").await, "echo: fresh");
    assert_eq!(saved_conversation(&state_file), Some(saved));
}

/// The notice is a status the person takes down: every client sees it go, and a client attaching
/// afterwards is not shown it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_dismissed_notice_comes_down_for_every_client_and_stays_down() {
    let dir = Scratch::new("agent-notice-dismiss");
    // The agents keep their conversations in the instance's Claude config directory.
    let store = dir.0.join("agent-home").join("projects");
    let command = env!("CARGO_BIN_EXE_wheel-fake-agent").to_string();
    let (url, agent, _) = restart_with_an_agent(&command, &dir.0, || {
        std::fs::remove_dir_all(&store).unwrap();
    })
    .await;
    let mut ws = connect(&url).await;
    let (notice, _) = notice_when_up(&mut ws, &agent).await;
    assert_eq!(notice, wheel_proto::AGENT_NOT_REOPENED);
    let mut watcher = connect(&url).await;
    send(
        &mut ws,
        ClientMsg::AgentNoticeDismiss {
            req: Some(710),
            agent: agent.clone(),
        },
    )
    .await;
    loop {
        if let ServerMsg::AgentNotice {
            agent,
            notice: None,
        } = recv(&mut watcher).await
        {
            assert_eq!(agent, agent);
            break;
        }
    }
    attach(&mut ws, &agent, 711).await;
    let again = tokio::time::timeout(Duration::from_millis(500), async {
        loop {
            if let ServerMsg::AgentNotice {
                notice: Some(notice),
                ..
            } = recv(&mut ws).await
            {
                return notice;
            }
        }
    })
    .await;
    assert!(again.is_err(), "{again:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_config_set_while_the_agent_is_starting_is_refused_at_once() {
    let mut timing = quick();
    timing.start_wait = Duration::from_millis(200);
    let (url, _, serving) = start_daemon_timed(&never_ready_agent(), None, timing).await;
    let (_, pane) = space(&url, "/tmp").await;
    let reply = pane_start_reply(&url, &pane, "first task").await;
    let ServerMsg::Started {
        agent: Some(agent),
        ..
    } = reply
    else {
        panic!("{reply:?}")
    };
    let mut ws = connect(&url).await;
    // The agent never leaves `Starting`, so a reply at all means the refusal did not wait for it.
    config_set_refused(&mut ws, &agent, 1, "model", "sonnet", "is still starting").await;
    serving.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_switch_in_an_agent_pane_saves_the_new_conversation_in_the_pane() {
    let dir = Scratch::new("agent-agents");
    let command = env!("CARGO_BIN_EXE_wheel-fake-agent").to_string();
    let state_file = dir.0.join("spaces.json");
    let (url, _, _) = start_daemon_with(&command, Some(state_file.clone())).await;
    let (_, agent) = agent_pane(&url, Some("first task")).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 899).await;
    let pane_conversation = || saved_conversation(&state_file);
    let first = pane_conversation().expect("the pane saved its conversation");
    let listed = conversations_of(&mut ws, &agent, 900).await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].id, first);
    assert!(listed[0].current, "{listed:?}");

    let second = switch_of(&mut ws, &agent, 901, None)
        .await
        .expect("a new conversation");
    assert_ne!(second, first);
    assert_eq!(pane_conversation(), None);
    assert_eq!(
        reply(&mut ws, &agent, "second task").await,
        "echo: second task"
    );
    assert_eq!(pane_conversation(), Some(second));

    let back = switch_of(&mut ws, &agent, 902, Some(&first))
        .await
        .expect("the first conversation again");
    assert_eq!(back, first);
    assert_eq!(pane_conversation(), Some(first));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attach_carries_the_daemons_clock() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    let before = wheel_proto::unix_ms_now();
    send(
        &mut ws,
        ClientMsg::AgentAttach {
            req: Some(1),
            agent: agent.clone(),
        },
    )
    .await;
    let sent = loop {
        if let ServerMsg::AgentAttached {
            req: Some(1), now, ..
        } = recv(&mut ws).await
        {
            break now;
        }
    };
    let after = wheel_proto::unix_ms_now();
    assert!(
        (before..=after).contains(&sent),
        "{before} <= {sent} <= {after}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn aborting_a_daemon_leaves_none_of_its_agents_running() {
    // Marked by an argument of its own, so only this daemon's agents count; the other tests'
    // daemons in this process run theirs concurrently.
    let dir = Scratch::new("abort-agents");
    let marker = dir.0.display().to_string();
    let command = format!(
        "{} --marker {marker}",
        env!("CARGO_BIN_EXE_wheel-fake-agent")
    );
    let (url, _, daemon) = start_daemon_with(&command, None).await;
    let ws = connect(&url).await;
    ready_agent(&url).await;
    let mine = || {
        let out = std::process::Command::new("pgrep")
            .args(["-f", &marker])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).lines().count()
    };
    assert!(mine() >= 1, "the agent is running");
    drop(ws);
    daemon.abort();
    for _ in common::until_hung() {
        if mine() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{} agent processes still running after abort", mine());
}

/// What `agent_attached` says about `agent`'s context use.
async fn attached_context(ws: &mut Ws, agent: &str, req: u64) -> Option<wheel_proto::ContextUse> {
    send(
        ws,
        ClientMsg::AgentAttach {
            req: Some(req),
            agent: agent.into(),
        },
    )
    .await;
    loop {
        if let ServerMsg::AgentAttached {
            req: Some(r),
            context,
            ..
        } = recv(ws).await
        {
            if r == req {
                return context;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_panes_context_use_follows_its_turns_and_survives_a_restart() {
    let dir = Scratch::new("context");
    let command = env!("CARGO_BIN_EXE_wheel-fake-agent").to_string();
    let (url, agent, _) = restart_with_an_agent(&command, &dir.0, || {}).await;

    // The first turn reported 10,000 of 200,000 tokens; the pane saved it, and the restarted
    // daemon shows it before the agent has spoken.
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.0.join("spaces.json")).unwrap()).unwrap();
    assert_eq!(
        saved["spaces"][0]["root"]["context"],
        serde_json::json!({ "used": 10_000, "size": 200_000 })
    );
    let mut ws = connect(&url).await;
    let restored = wheel_proto::ContextUse {
        used: 10_000,
        size: 200_000,
    };
    assert_eq!(
        attached_context(&mut ws, &agent, 500).await,
        Some(restored)
    );

    // A compaction shrinks it, and every client hears so.
    let text = reply(&mut ws, &agent, "context compacted").await;
    assert_eq!(text, "echo: context compacted");
    let compacted = wheel_proto::ContextUse {
        used: 8_000,
        size: 200_000,
    };
    assert_eq!(compacted.percent(), 4);
    assert_eq!(
        attached_context(&mut ws, &agent, 501).await,
        Some(compacted)
    );

    // A new conversation starts empty.
    send(
        &mut ws,
        ClientMsg::AgentConversationNew {
            req: Some(502),
            agent: agent.clone(),
        },
    )
    .await;
    loop {
        match recv(&mut ws).await {
            ServerMsg::AgentContext {
                agent: s,
                context: None,
            } if s == agent => break,
            ServerMsg::Error {
                req: Some(502),
                message,
                ..
            } => panic!("{message}"),
            _ => {}
        }
    }
    assert_eq!(attached_context(&mut ws, &agent, 503).await, None);
}

/// Ask which view `pane` is in, switching it to `to` first when given: the view and the
/// conversation it shows, or the daemon's refusal.
/// What a hook of the agent in terminal `pane` reports.
async fn report_status(ws: &mut Ws, req: u64, pane: &str, status: wheel_proto::ReportedStatus) {
    send(
        ws,
        ClientMsg::PaneReport {
            req: Some(req),
            pane: pane.into(),
            status,
            reason: None,
        },
    )
    .await;
    loop {
        match recv(ws).await {
            ServerMsg::Ok { req: r } if r == req => return,
            ServerMsg::Error {
                req: Some(r),
                message,
                ..
            } if r == req => panic!("{message}"),
            _ => {}
        }
    }
}

async fn pane_view(
    ws: &mut Ws,
    req: u64,
    pane: &str,
    to: Option<wheel_proto::PaneView>,
) -> Result<(Option<wheel_proto::PaneView>, Option<String>), String> {
    send(
        ws,
        ClientMsg::PaneView {
            req: Some(req),
            pane: pane.into(),
            to,
        },
    )
    .await;
    loop {
        match recv(ws).await {
            ServerMsg::PaneView {
                req: r,
                view,
                conversation,
                ..
            } if r == req => return Ok((view, conversation)),
            ServerMsg::Error {
                req: Some(r),
                message,
                ..
            } if r == req => return Err(message),
            _ => {}
        }
    }
}

/// What `pane` shows: its kind as the layout has it.
async fn pane_kind(ws: &mut Ws, pane: &str) -> wheel_proto::PaneKind {
    send(ws, ClientMsg::Status { req: Some(98) }).await;
    let spaces = loop {
        if let ServerMsg::Status { spaces, .. } = recv(ws).await {
            break spaces;
        }
    };
    spaces
        .iter()
        .flat_map(|s| wheel_proto_panes(&s.root))
        .find(|(id, _)| id == pane)
        .map(|(_, kind)| kind)
        .expect("pane in the layout")
}

fn wheel_proto_panes(node: &wheel_proto::Node) -> Vec<(String, wheel_proto::PaneKind)> {
    match node {
        wheel_proto::Node::Pane { id, kind, .. } => vec![(id.clone(), kind.clone())],
        wheel_proto::Node::Split { a, b, .. } => {
            let mut all = wheel_proto_panes(a);
            all.extend(wheel_proto_panes(b));
            all
        }
    }
}

/// Type `bytes` on a terminal's own stream.
async fn type_bytes(stream: &mut common::TermWs, bytes: &[u8]) {
    stream.send(Message::binary(bytes.to_vec())).await.unwrap();
}

async fn type_line(stream: &mut common::TermWs, line: &str) {
    type_bytes(stream, format!("{line}\r").as_bytes()).await;
}

/// Terminal `term`'s own stream, from a fresh replay.
async fn term_attach(url: &str, term: &str) -> common::TermWs {
    common::term_attach(url, TOKEN, term).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pane_shows_a_claude_conversation_as_a_terminal_or_a_chat_one_program_at_a_time() {
    use wheel_proto::{PaneKind, PaneView};
    const ID: &str = "7b07b07b-1111-4222-8333-444455556666";
    let dir = Scratch::new("views");
    // Canonical, as the directory Claude Code reports running in is.
    let root = std::fs::canonicalize(&dir.0).unwrap();
    let work = root.join("work");
    let home = root.join("claude-home");
    let bin = root.join("bin");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    // The stand-in for Claude Code in a terminal is the fake agent run as `claude`, keeping its
    // agent where the fake agent pane's store is: the same store, as the real two share one.
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_wheel-fake-agent"), bin.join("claude")).unwrap();
    let project: String = work
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let store = home.join("projects").join(project);
    std::fs::create_dir_all(&store).unwrap();
    let shell = root.join("shell");
    std::fs::write(
        &shell,
        format!(
            "#!/bin/sh\nexport PATH={}:$PATH CLAUDE_CONFIG_DIR={} PS1='$ '\nexec /bin/sh -i\n",
            bin.display(),
            home.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&shell, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::write(
        work.join("wheel.toml"),
        format!("[terminal]\nshell = \"{}\"\n", shell.display()),
    )
    .unwrap();
    let command = env!("CARGO_BIN_EXE_wheel-fake-agent");
    // A daemon with a layout file samples its terminals, as one always does in production.
    let (url, _, _daemon) = start_daemon_with(command, Some(root.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    let (_, pane) = space(&url, &work.to_string_lossy()).await;
    client_op(
        &mut ws,
        399,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(399),
            pane: pane.clone(),
            kind: wheel_proto::NewPaneKind::Terminal,
            artifact: None,
            scope: None,
            url: None,
            plugin: None,
        },
    )
    .await;
    let term_of = |kind: PaneKind| match kind {
        PaneKind::Terminal { term, agent, .. } => (term, agent),
        other => panic!("not a terminal: {other:?}"),
    };
    let (term, _) = term_of(pane_kind(&mut ws, &pane).await);

    // A plain shell has no conversation to show as a chat.
    assert_eq!(
        pane_view(&mut ws, 400, &pane, None).await,
        Ok((Some(PaneView::Terminal), None))
    );
    let refused = pane_view(&mut ws, 401, &pane, Some(PaneView::Agent))
        .await
        .unwrap_err();
    assert!(refused.contains("not running Claude Code"), "{refused}");

    // Claude Code in the terminal takes a message.
    let mut shell = term_attach(&url, &term).await;
    type_line(&mut shell, &format!("claude --session-id {ID}")).await;
    let shown = output_until(&mut shell, &format!("claude-fake {ID} ready")).await;
    assert!(shown.contains("ready"), "{shown:?}");
    type_line(&mut shell, "first from the terminal").await;
    let shown = output_until(&mut shell, "echo: first from the terminal").await;
    assert!(shown.contains("echo: first from"), "{shown:?}");
    // The pane reads back that it shows that conversation once the daemon has seen the agent.
    let mut seen = None;
    for _ in common::until_hung() {
        seen = pane_view(&mut ws, 402, &pane, None).await.unwrap().1;
        if seen.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(seen.as_deref(), Some(ID));

    // As a chat: the TUI quits, the agent loads the conversation, and the message is in it.
    assert_eq!(
        pane_view(&mut ws, 403, &pane, Some(PaneView::Agent)).await,
        Ok((Some(PaneView::Agent), Some(ID.into())))
    );
    let PaneKind::Agent { agent, place, .. } = pane_kind(&mut ws, &pane).await else {
        panic!("the pane is an agent pane")
    };
    // The config directory Claude Code used is picked.
    assert_eq!(
        place.map(|p| *p),
        Some(wheel_proto::AgentPlace {
            env: [(
                "CLAUDE_CONFIG_DIR".to_string(),
                home.to_string_lossy().into_owned()
            )]
            .into(),
        })
    );
    let events = transcript_when(&mut ws, &agent, |e| e.len() >= 4).await;
    assert_eq!(
        events[0],
        AgentEvent::User {
            turn: 1,
            text: "first from the terminal".into()
        },
        "{events:?}"
    );
    // While a turn runs the pane stays a chat, and says why.
    send(
        &mut ws,
        ClientMsg::AgentSend {
            req: Some(407),
            agent: agent.clone(),
            text: "work slowly 1".into(),
        },
    )
    .await;
    let refused = pane_view(&mut ws, 408, &pane, Some(PaneView::Terminal))
        .await
        .unwrap_err();
    assert!(refused.contains("working on a turn"), "{refused}");
    // Its reply carries the slow turn's echo too, which ran first.
    let answered = reply(&mut ws, &agent, "second from the chat").await;
    assert!(
        answered.ends_with("echo: second from the chat"),
        "{answered}"
    );

    // The chat's model and mode are the person's choice, not the agent's defaults.
    for (req, config, value) in [(409, "model", "sonnet"), (410, "mode", "plan")] {
        client_op(
            &mut ws,
            req,
            ClientMsg::AgentConfigSet {
                req: Some(req),
                agent: agent.clone(),
                config: config.into(),
                value: value.into(),
            },
        )
        .await;
    }

    // Back in a terminal: Claude Code resumes the conversation, the chat's message in it.
    assert_eq!(
        pane_view(&mut ws, 404, &pane, Some(PaneView::Terminal)).await,
        Ok((Some(PaneView::Terminal), Some(ID.into())))
    );
    let (term, term_agent) = term_of(pane_kind(&mut ws, &pane).await);
    assert_eq!(term_agent.map(|a| a.conversation).as_deref(), Some(ID));
    let mut shell = term_attach(&url, &term).await;
    let shown = output_until(&mut shell, &format!("claude-fake {ID} ready")).await;
    assert!(
        shown.contains("> second from the chat") && shown.contains("> first from the terminal"),
        "{shown:?}"
    );
    // The agent the chat ran in is gone with it.
    send(
        &mut ws,
        ClientMsg::AgentSend {
            req: Some(405),
            agent: agent.clone(),
            text: "anyone there".into(),
        },
    )
    .await;
    let ended = loop {
        if let ServerMsg::Error {
            req: Some(405),
            message,
            ..
        } = recv(&mut ws).await
        {
            break message;
        }
    };
    assert!(ended.contains(&agent), "{ended}");

    // Back to the chat: the new agent view has the model and mode the pane had before.
    let mut seen = None;
    for _ in common::until_hung() {
        seen = pane_view(&mut ws, 411, &pane, None).await.unwrap().1;
        if seen.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(seen.as_deref(), Some(ID));
    assert_eq!(
        pane_view(&mut ws, 412, &pane, Some(PaneView::Agent)).await,
        Ok((Some(PaneView::Agent), Some(ID.into())))
    );
    let PaneKind::Agent { agent: again, visited, .. } = pane_kind(&mut ws, &pane).await else {
        panic!("the pane is an agent pane")
    };
    // The pane's visited list is carried through the terminal and back.
    assert_eq!(visited, [ID.to_string()]);
    let mut options = config_of(&mut ws, &again, 413).await;
    for _ in common::until_hung() {
        if !options.is_empty()
            && current(&options, "model") == "sonnet"
            && current(&options, "mode") == "plan"
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        options = config_of(&mut ws, &again, 414).await;
    }
    assert_eq!(current(&options, "model"), "sonnet", "{options:?}");
    assert_eq!(current(&options, "mode"), "plan", "{options:?}");
    let term = match pane_view(&mut ws, 415, &pane, Some(PaneView::Terminal)).await {
        Ok(_) => term_of(pane_kind(&mut ws, &pane).await).0,
        Err(e) => panic!("{e}"),
    };
    let mut shell = term_attach(&url, &term).await;
    output_until(&mut shell, &format!("claude-fake {ID} ready")).await;

    // Quitting Claude Code leaves a plain terminal with no conversation, however briefly it ran.
    type_line(&mut shell, "/exit").await;
    let mut now = pane_view(&mut ws, 406, &pane, None).await;
    for _ in common::until_hung() {
        if now == Ok((Some(PaneView::Terminal), None)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        now = pane_view(&mut ws, 406, &pane, None).await;
    }
    assert_eq!(now, Ok((Some(PaneView::Terminal), None)));
    let (still, _) = term_of(pane_kind(&mut ws, &pane).await);
    assert_eq!(still, term, "the same shell carries on");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pane_shows_a_codex_conversation_as_a_terminal_or_a_chat_one_program_at_a_time() {
    use wheel_proto::{PaneKind, PaneView};
    let dir = Scratch::new("codex-views");
    // Canonical, as the directory Codex reports running in is.
    let root = std::fs::canonicalize(&dir.0).unwrap();
    let work = root.join("work");
    let home = root.join("codex-home");
    let bin = root.join("bin");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    // The stand-in for the Codex TUI is the fake agent run as `codex`, over the rollouts the fake
    // `codex app-server` keeps: the same store, as the real two share one.
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_wheel-fake-agent"), bin.join("codex")).unwrap();
    let shell = root.join("shell");
    std::fs::write(
        &shell,
        format!(
            "#!/bin/sh\nexport PATH={}:$PATH CODEX_HOME={} PS1='$ '\nexec /bin/sh -i\n",
            bin.display(),
            home.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&shell, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::write(
        work.join("wheel.toml"),
        format!("[terminal]\nshell = \"{}\"\n", shell.display()),
    )
    .unwrap();
    let command = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let (url, _, _daemon) = start_daemon_with(command, Some(root.join("spaces.json"))).await;
    let mut ws = connect(&url).await;
    let (_, pane) = space(&url, &work.to_string_lossy()).await;
    client_op(
        &mut ws,
        499,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(499),
            pane: pane.clone(),
            kind: wheel_proto::NewPaneKind::Terminal,
            artifact: None,
            scope: None,
            url: None,
            plugin: None,
        },
    )
    .await;
    let term_of = |kind: PaneKind| match kind {
        PaneKind::Terminal { term, agent, .. } => (term, agent),
        other => panic!("not a terminal: {other:?}"),
    };
    let (term, _) = term_of(pane_kind(&mut ws, &pane).await);

    // Codex in the terminal takes a message.
    let mut shell = term_attach(&url, &term).await;
    type_line(&mut shell, "codex").await;
    output_until(&mut shell, " ready").await;
    type_line(&mut shell, "first from the terminal").await;
    output_until(&mut shell, "echo: first from the terminal").await;
    // The pane reads back the thread once the daemon has seen the agent.
    let mut seen = None;
    for _ in common::until_hung() {
        seen = pane_view(&mut ws, 500, &pane, None).await.unwrap().1;
        if seen.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let thread = seen.expect("the pane shows Codex's thread");

    // The pane switches by what Codex's hooks reported. Nothing reported: allowed (case 6, driven
    // by the first switch in the Claude test); here a working turn and a waiting prompt refuse.
    for (req, status, why) in [
        (
            501,
            wheel_proto::ReportedStatus::Working,
            "in the middle of a turn",
        ),
        (503, wheel_proto::ReportedStatus::NeedsYou, "waiting on you"),
    ] {
        report_status(&mut ws, req, &pane, status).await;
        let refused = pane_view(&mut ws, req + 1, &pane, Some(PaneView::Agent))
            .await
            .unwrap_err();
        assert!(refused.contains(why), "{status:?}: {refused}");
        assert!(
            matches!(pane_kind(&mut ws, &pane).await, PaneKind::Terminal { .. }),
            "a refused switch leaves the terminal"
        );
    }
    type_line(&mut shell, "work slowly").await;
    output_until(&mut shell, "echo: work slowly").await;
    // Esc alone while it works is an interrupt: idle at once, so the switch below is allowed.
    report_status(&mut ws, 505, &pane, wheel_proto::ReportedStatus::Working).await;
    type_bytes(&mut shell, b"\x1b").await;
    for _ in common::until_hung() {
        if layout(&url).await["spaces"][0]["root"]["status"]["kind"] != "working" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // As a chat: Codex quits, the app-server loads the thread, and both exchanges are in it.
    assert_eq!(
        pane_view(&mut ws, 502, &pane, Some(PaneView::Agent)).await,
        Ok((Some(PaneView::Agent), Some(thread.clone())))
    );
    let PaneKind::Agent { agent, harness, .. } = pane_kind(&mut ws, &pane).await else {
        panic!("the pane is an agent pane")
    };
    assert_eq!(harness, "codex");
    let events = transcript_when(&mut ws, &agent, |e| e.len() >= 8).await;
    assert_eq!(
        events[0],
        AgentEvent::User {
            turn: 1,
            text: "first from the terminal".into()
        },
        "{events:?}"
    );
    assert!(
        events.contains(&AgentEvent::Text {
            text: "echo: work slowly".into()
        }),
        "{events:?}"
    );
    // While a turn runs the pane stays a chat, and says why.
    send(
        &mut ws,
        ClientMsg::AgentSend {
            req: Some(507),
            agent: agent.clone(),
            text: "work slowly".into(),
        },
    )
    .await;
    let refused = pane_view(&mut ws, 508, &pane, Some(PaneView::Terminal))
        .await
        .unwrap_err();
    assert!(refused.contains("working on a turn"), "{refused}");
    send(
        &mut ws,
        ClientMsg::AgentCancel {
            req: Some(509),
            agent: agent.clone(),
        },
    )
    .await;
    loop {
        if let ServerMsg::Agent { event, .. } = recv(&mut ws).await {
            if matches!(event.event, AgentEvent::TurnEnd { .. }) {
                break;
            }
        }
    }
    let answered = reply(&mut ws, &agent, "second from the chat").await;
    assert!(
        answered.ends_with("echo: second from the chat"),
        "{answered}"
    );

    codex_config_ok(&mut ws, &agent, 512, "reviewer", "user").await;
    // Back in a terminal: `codex resume` shows the thread, the chat's message in it.
    assert_eq!(
        pane_view(&mut ws, 504, &pane, Some(PaneView::Terminal)).await,
        Ok((Some(PaneView::Terminal), Some(thread.clone())))
    );
    let (term, agent) = term_of(pane_kind(&mut ws, &pane).await);
    let agent = agent.expect("the terminal runs Codex");
    assert_eq!(
        (agent.name.as_str(), agent.conversation.as_str()),
        ("codex", thread.as_str())
    );
    let mut shell = term_attach(&url, &term).await;
    let shown = output_until(&mut shell, &format!("codex-fake {thread} ready")).await;
    assert!(
        shown.contains("> second from the chat") && shown.contains("> first from the terminal"),
        "{shown:?}"
    );
    // Model a native TUI permission change in its own store. Returning to chat must not replay
    // the old chat's reviewer/policy/sandbox over the destination's persisted settings.
    edit_codex_permissions(&home, &thread, |settings| {
        settings["approvalsReviewer"] = serde_json::json!("auto_review");
        settings["approvalPolicy"] = serde_json::json!("never");
        settings["sandbox"] = serde_json::json!({"type": "readOnly", "networkAccess": false});
    });
    pane_view(&mut ws, 513, &pane, Some(PaneView::Agent)).await.unwrap();
    let PaneKind::Agent { agent, .. } = pane_kind(&mut ws, &pane).await else { panic!("agent pane") };
    transcript_when(&mut ws, &agent, |events| events.len() >= 4).await;
    let options = config_of(&mut ws, &agent, 514).await;
    assert_eq!(current(&options, "reviewer"), "auto_review");
    assert_eq!(current(&options, "mode"), "never");
    assert_eq!(current(&options, "sandbox"), "read-only");
}

/// A daemon that cannot write its shell integration says so in `status`, and one that wrote it
/// with no `wheel` beside it says that; the person sees both in Settings.
#[tokio::test]
async fn status_reports_shell_integration_problem() {
    let dir = std::env::temp_dir().join(format!("wheel-shell-problem-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let blocker = dir.join("file");
    std::fs::write(&blocker, "x").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    // The instance directory sits under a regular file, so no integration file can be written.
    let state = wheeld::AppState::new(
        "/dev/null".into(),
        TOKEN.into(),
        blocker.join("instance"),
        env!("CARGO_BIN_EXE_wheeld").into(),
    );
    state.set_control(format!("ws://{addr}/ws"), dir.join("token"), None);
    let daemon = common::Daemon::serve(listener, state);
    let mut ws = connect(&format!("ws://{addr}/ws?token={TOKEN}")).await;
    send(&mut ws, ClientMsg::Status { req: Some(9200) }).await;
    loop {
        if let ServerMsg::Status {
            req: Some(9200),
            shell_integration,
            ..
        } = recv(&mut ws).await
        {
            let problem = shell_integration.expect("a problem is reported");
            assert!(
                problem.starts_with("cannot write the shell integration"),
                "{problem}"
            );
            break;
        }
    }
    daemon.abort();
    common::remove(&dir);
}

/// An artifact request in the default folder: `ends_with_pane` and `expires_in` are its lifetime.
fn lived(name: &str, ends_with_pane: Option<&str>, expires_in: Option<u64>) -> ClientMsg {
    ClientMsg::ArtifactNew {
        renderer: None,
        files: vec![],
        reply_to: None,
        webhook: None,
        description: None,
        url: None,
        req: Some(70),
        name: name.into(),
        scope: Some(wheel_proto::ArtifactScope::Project),
        space: None, pane: None,
        path: None,
        ends_with_pane: ends_with_pane.map(String::from),
        expires_in,
        by: None,
    }
}

async fn artifact_reply(ws: &mut Ws, msg: ClientMsg) -> Result<wheel_proto::ArtifactInfo, String> {
    // The daemon has no active space to default to: aim the request at the first space, unless it
    // names one.
    send(ws, ClientMsg::Status { req: Some(9100) }).await;
    let first = loop {
        if let ServerMsg::Status { req: Some(9100), spaces, .. } = recv(ws).await {
            break spaces.first().map(|s| s.id.clone());
        }
    };
    let mut value = serde_json::to_value(&msg).unwrap();
    if let (Some(first), true) = (first, value.get("space").is_none_or(|s| s.is_null())) {
        value["space"] = first.into();
    }
    send(ws, serde_json::from_value(value).unwrap()).await;
    loop {
        match recv(ws).await {
            ServerMsg::Artifact { artifact, .. } => return Ok(artifact),
            ServerMsg::Error { message, .. } => return Err(message),
            _ => {}
        }
    }
}

#[tokio::test]
async fn an_artifact_lives_until_its_creator_ends_it_and_a_plain_one_never_ends() {
    let (url, _, daemon) = start_daemon_with(env!("CARGO_BIN_EXE_wheel-fake-agent"), None).await;
    let dir = std::env::temp_dir().join(format!("wheel-lifetime-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (_, pane) = space(&url, &dir.to_string_lossy()).await;
    start_agent(&url, &pane, None).await;
    let mut ws = connect(&url).await;
    let folder = |name: &str| dir.join(".wheel/artifacts").join(name);

    let agent = artifact_reply(&mut ws, lived("agent", Some(&pane), None))
        .await
        .unwrap();
    assert_eq!(agent.ends_with_pane.as_deref(), Some(pane.as_str()));
    let timed = artifact_reply(&mut ws, lived("timed", None, Some(3600)))
        .await
        .unwrap();
    let expires_at = timed.expires_at.expect("an expiry");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(
        (now + 3590..=now + 3610).contains(&expires_at),
        "{expires_at} vs {now}"
    );
    let soon = artifact_reply(&mut ws, lived("soon", None, Some(600)))
        .await
        .unwrap();
    assert!(soon.expires_at.is_some());
    let plain = artifact_reply(&mut ws, lived("plain", None, None))
        .await
        .unwrap();
    assert_eq!((plain.ends_with_pane, plain.expires_at), (None, None));

    // A lifetime is refused where it could never be carried out.
    let mut elsewhere = lived("away", Some(&pane), None);
    if let ClientMsg::ArtifactNew { path, .. } = &mut elsewhere {
        *path = Some(dir.join("away").display().to_string());
    }
    assert!(artifact_reply(&mut ws, elsewhere)
        .await
        .unwrap_err()
        .contains("--path"));
    assert!(artifact_reply(&mut ws, lived("ghost", Some("p999"), None))
        .await
        .unwrap_err()
        .contains("not an agent pane"));
    assert!(!folder("away").exists() && !folder("ghost").exists());

    // Nothing is out of time yet, so a sweep deletes nothing.
    daemon.sweep_artifacts();
    for name in ["agent", "timed", "soon", "plain"] {
        assert!(folder(name).is_dir(), "{name}");
    }

    // After its seconds, the expiring one goes and the rest stay.
    daemon.sweep_artifacts_after(601);
    assert!(!folder("soon").exists());
    let entries = std::fs::read_to_string(dir.join("wheel.toml")).unwrap();
    assert!(!entries.contains("[artifacts.soon]"), "{entries}");
    for name in ["agent", "timed", "plain"] {
        assert!(folder(name).is_dir(), "{name}");
    }

    // Closing the pane ends the agent, and with it the artifact that asked to.
    client_op(
        &mut ws,
        71,
        ClientMsg::PaneClose {
            req: Some(71),
            pane,
            force: false,
        },
    )
    .await;
    for _ in common::until_hung() {
        if !folder("agent").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!folder("agent").exists());
    let entries = std::fs::read_to_string(dir.join("wheel.toml")).unwrap();
    assert!(!entries.contains("[artifacts.agent]"), "{entries}");
    for name in ["timed", "plain"] {
        assert!(folder(name).is_dir(), "{name}");
    }
    daemon.abort();
    common::remove(&dir);
}

#[tokio::test]
async fn an_expiring_artifact_in_a_closed_space_is_swept_after_a_restart() {
    let dir = std::env::temp_dir().join(format!("wheel-lifetime-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let project = dir.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let state_file = dir.join("instance").join("spaces.json");
    std::fs::create_dir_all(state_file.parent().unwrap()).unwrap();
    let folder = project.join(".wheel/artifacts/short");

    let (url, _, first) = start_daemon_with(
        env!("CARGO_BIN_EXE_wheel-fake-agent"),
        Some(state_file.clone()),
    )
    .await;
    let (space_id, _) = space(&url, &project.to_string_lossy()).await;
    let mut ws = connect(&url).await;
    artifact_reply(&mut ws, lived("short", None, Some(600)))
        .await
        .unwrap();
    assert!(folder.is_dir());
    client_op(
        &mut ws,
        72,
        ClientMsg::SpaceClose {
            req: Some(72),
            id: space_id,
            if_empty: false,
        },
    )
    .await;
    first.abort();

    // The restarted daemon has no space for the project, so only what the first one wrote down
    // tells it where to look.
    let (_, _, second) =
        start_daemon_with(env!("CARGO_BIN_EXE_wheel-fake-agent"), Some(state_file)).await;
    second.sweep_artifacts_after(601);
    assert!(!folder.exists(), "{}", folder.display());
    let listed = std::fs::read_to_string(project.join("wheel.toml")).unwrap_or_default();
    assert!(!listed.contains("[artifacts.short]"), "{listed}");
    second.abort();
    common::remove(&dir);
}

/// The agents `status` lists, as JSON.
async fn status_agents(ws: &mut Ws, req: u64) -> serde_json::Value {
    send(ws, ClientMsg::Status { req: Some(req) }).await;
    loop {
        if let ServerMsg::Status {
            req: Some(r),
            agents,
            ..
        } = recv(ws).await
        {
            if r == req {
                return serde_json::to_value(agents).unwrap();
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn status_lists_each_agent_and_a_missing_program_refuses_the_start_naming_it() {
    let fake = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let (url, _, daemon) = start_daemon_with(fake, None).await;
    let (_, pane) = space(&url, "/tmp").await;
    let mut ws = connect(&url).await;

    let agents = status_agents(&mut ws, 9300).await;
    let by_name = |name: &str| {
        agents
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name)
            .unwrap_or_else(|| panic!("{name} is not listed: {agents}"))
            .clone()
    };
    let claude = by_name("claude");
    assert_eq!(claude["command"], fake);
    assert_eq!(claude["found"], true);
    assert_eq!(claude["path"], fake);
    let codex = by_name("codex");
    assert_eq!(codex["command"], fake);
    assert_eq!(codex["found"], true);

    // Pointing claude at a program that is not there reports why, and the start names it.
    send(
        &mut ws,
        ClientMsg::SettingSet {
            req: Some(9301),
            key: "agent.claude.command".into(),
            value: "/no/such/claude".into(),
            space: None,
            machine: true,
        },
    )
    .await;
    loop {
        if matches!(
            recv(&mut ws).await,
            ServerMsg::Settings {
                req: Some(9301),
                ..
            }
        ) {
            break;
        }
    }
    let claude = status_agents(&mut ws, 9302)
        .await
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "claude")
        .unwrap()
        .clone();
    assert_eq!(claude["found"], false);
    assert!(claude["path"].is_null(), "{claude}");
    assert!(
        claude["why"].as_str().unwrap().contains("/no/such/claude"),
        "{claude}"
    );
    let before = layout(&url).await;
    send(
        &mut ws,
        ClientMsg::PaneStart {
            req: Some(9303),
            pane: pane.clone(),
            kind: StartKind::Agent,
            message: None,
            agent: Some("claude".into()),
            model: None,
            permission_mode: None,
            sandbox: None,
            dir: None,
        },
    )
    .await;
    loop {
        if let ServerMsg::Error {
            req: Some(9303),
            message,
            ..
        } = recv(&mut ws).await
        {
            assert!(
                message.contains("agent claude cannot start")
                    && message.contains("/no/such/claude"),
                "{message}"
            );
            break;
        }
    }
    // A name no agent has is refused too, and neither start changed the layout.
    send(
        &mut ws,
        ClientMsg::PaneStart {
            req: Some(9304),
            pane,
            kind: StartKind::Agent,
            message: None,
            agent: Some("gemini".into()),
            model: None,
            permission_mode: None,
            sandbox: None,
            dir: None,
        },
    )
    .await;
    loop {
        if let ServerMsg::Error {
            req: Some(9304),
            message,
            ..
        } = recv(&mut ws).await
        {
            assert!(message.contains("no agent gemini"), "{message}");
            break;
        }
    }
    assert_eq!(layout(&url).await, before);
    daemon.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_pane_names_its_agent_and_keeps_it_across_a_restart() {
    let dir = Scratch::new("agent-pane-names-agent");
    let state_file = dir.0.join("spaces.json");
    let fake = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let (url, _, first) = start_daemon_with(fake, Some(state_file.clone())).await;
    let (_, pane) = space(&url, "/tmp").await;
    let mut ws = connect(&url).await;
    let started = client_op(
        &mut ws,
        9310,
        ClientMsg::PaneStart {
            req: Some(9310),
            pane,
            kind: StartKind::Agent,
            message: None,
            agent: Some("claude".into()),
            model: None,
            permission_mode: None,
            sandbox: None,
            dir: None,
        },
    )
    .await;
    assert!(matches!(started, ServerMsg::Started { .. }), "{started:?}");
    assert_eq!(layout(&url).await["spaces"][0]["root"]["harness"], "claude");
    // The saved layout holds it, so a restart runs the pane's own agent again.
    let saved = || -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap()
    };
    assert_eq!(saved()["spaces"][0]["root"]["harness"], "claude");
    first.abort();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (url, _, second) = start_daemon_with(fake, Some(state_file.clone())).await;
    assert_eq!(layout(&url).await["spaces"][0]["root"]["harness"], "claude");
    second.abort();
}

/// A new space with a Codex pane whose agent is ready; returns the agent name.
async fn codex_agent(url: &str) -> String {
    let (_, pane) = space(url, "/tmp").await;
    start_agent_as(url, &pane, None, Some("codex")).await
}

/// `pane_start` for `agent` with a permission mode and sandbox: the agent, or the daemon's
/// refusal.
async fn start_with_permissions(
    url: &str,
    pane: &str,
    agent: &str,
    permission_mode: Option<&str>,
    sandbox: Option<&str>,
) -> Result<String, String> {
    let mut ws = connect(url).await;
    send(
        &mut ws,
        ClientMsg::PaneStart {
            req: Some(9400),
            pane: pane.into(),
            kind: StartKind::Agent,
            message: None,
            agent: Some(agent.into()),
            permission_mode: permission_mode.map(String::from),
            sandbox: sandbox.map(String::from),
            model: None,
            dir: None,
        },
    )
    .await;
    loop {
        match recv(&mut ws).await {
            ServerMsg::Started {
                req: 9400,
                agent: Some(agent),
                ..
            } => return Ok(agent),
            ServerMsg::Error {
                req: Some(9400),
                message,
                ..
            } => return Err(message),
            _ => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claude_pane_starts_in_the_permission_mode_it_was_asked_for() {
    let url = start_daemon().await;
    let (_, pane) = space(&url, "/tmp").await;
    let agent = start_with_permissions(&url, &pane, "claude", Some("acceptEdits"), None)
        .await
        .unwrap();
    let root = layout(&url).await["spaces"][0]["root"].clone();
    assert_eq!(root["permission_mode"], "acceptEdits", "{root}");
    assert!(root.get("sandbox").is_none(), "{root}");

    // The status reports the mode the agent is in now, not the one it started in.
    let mut ws = connect(&url).await;
    client_op(
        &mut ws,
        9401,
        ClientMsg::AgentConfigSet {
            req: Some(9401),
            agent,
            config: "mode".into(),
            value: "plan".into(),
        },
    )
    .await;
    let root = layout(&url).await["spaces"][0]["root"].clone();
    assert_eq!(root["permission_mode"], "plan", "{root}");

    // An invalid mode fails, names the valid ones, and leaves the pane as it was.
    let (_, other) = space(&url, "/tmp").await;
    let before = layout(&url).await;
    let error = start_with_permissions(&url, &other, "claude", Some("yolo"), None)
        .await
        .unwrap_err();
    assert!(
        error.contains("yolo") && error.contains("acceptEdits") && error.contains("plan"),
        "{error}"
    );
    let error = start_with_permissions(&url, &other, "claude", None, Some("read-only"))
        .await
        .unwrap_err();
    assert!(error.contains("no sandbox"), "{error}");
    assert_eq!(layout(&url).await, before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crashed_agent_restarts_in_the_mode_it_was_in() {
    let url = start_daemon().await;
    let (_, pane) = space(&url, "/tmp").await;
    let agent = start_with_permissions(&url, &pane, "claude", Some("acceptEdits"), None)
        .await
        .unwrap();
    let mut ws = connect(&url).await;
    client_op(
        &mut ws,
        9402,
        ClientMsg::AgentConfigSet {
            req: Some(9402),
            agent: agent.clone(),
            config: "mode".into(),
            value: "plan".into(),
        },
    )
    .await;
    attach_and_send(&mut ws, &agent, "die now").await;
    loop {
        if let ServerMsg::Agent {
            event:
                StampedEvent {
                    event: AgentEvent::Error { turn: None, .. },
                    ..
                },
            ..
        } = recv(&mut ws).await
        {
            break;
        }
    }
    let waited = agent_wait(&mut ws, &agent, common::HANG.as_secs_f64(), 9403).await;
    assert!(
        matches!(waited, ServerMsg::AgentWaited { ready: true, .. }),
        "{waited:?}"
    );
    let root = layout(&url).await["spaces"][0]["root"].clone();
    assert_eq!(root["permission_mode"], "plan", "{root}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relaunched_agent_keeps_the_model_picked_mid_chat() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    config_of(&mut ws, &agent, 1).await;
    send_config_set(&mut ws, &agent, 2, "model", "sonnet").await;
    while !matches!(recv(&mut ws).await, ServerMsg::Ok { req: 2 }) {}
    attach_and_send(&mut ws, &agent, "die now").await;
    loop {
        if let ServerMsg::Agent {
            event:
                StampedEvent {
                    event: AgentEvent::Error { turn: None, .. },
                    ..
                },
            ..
        } = recv(&mut ws).await
        {
            break;
        }
    }
    let waited = agent_wait(&mut ws, &agent, common::HANG.as_secs_f64(), 9).await;
    assert!(
        matches!(waited, ServerMsg::AgentWaited { ready: true, .. }),
        "{waited:?}"
    );
    let text = reply(&mut ws, &agent, "show model").await;
    assert!(text.contains("model: sonnet"), "{text:?}");
    // A new conversation is another process, started on the same pick.
    switch_of(&mut ws, &agent, 11, None).await.unwrap();
    let text = reply(&mut ws, &agent, "show model").await;
    assert!(text.contains("model: sonnet"), "{text:?}");
    // So is the agent of a pane forked from it.
    send(&mut ws, ClientMsg::AgentFork { req: Some(14), agent: agent.clone(), turns: 1 }).await;
    let forked = loop {
        match recv(&mut ws).await {
            ServerMsg::Started { req: 14, agent, .. } => break agent.expect("a fork starts an agent"),
            ServerMsg::Error { req: Some(14), message, .. } => panic!("{message}"),
            _ => {}
        }
    };
    let mut fork_ws = connect(&url).await;
    config_of(&mut fork_ws, &forked, 15).await;
    let text = reply(&mut fork_ws, &forked, "show model").await;
    assert!(text.contains("model: sonnet"), "{text:?}");
    // The agent's default, once picked, is named too: a resumed conversation keeps its last model.
    send_config_set(&mut ws, &agent, 12, "model", "default").await;
    while !matches!(recv(&mut ws).await, ServerMsg::Ok { req: 12 }) {}
    switch_of(&mut ws, &agent, 13, None).await.unwrap();
    let text = reply(&mut ws, &agent, "show model").await;
    assert!(text.contains("model: default"), "{text:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_pane_starts_with_its_approval_policy_and_sandbox() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let (_, pane) = space(&url, "/tmp").await;
    let agent = start_with_permissions(
        &url,
        &pane,
        "codex",
        Some("on-request"),
        Some("workspace-write"),
    )
    .await
    .unwrap();
    attach(&mut ws, &agent, 40).await;
    let text = reply(&mut ws, &agent, "show setup").await;
    assert!(text.contains("policy=on-request"), "{text:?}");
    assert!(text.contains("sandbox: workspace-write"), "{text:?}");
    let root = layout(&url).await["spaces"][0]["root"].clone();
    assert_eq!(root["permission_mode"], "on-request", "{root}");
    assert_eq!(root["sandbox"], "workspace-write", "{root}");

    let (_, other) = space(&url, "/tmp").await;
    let error = start_with_permissions(&url, &other, "codex", Some("plan"), None)
        .await
        .unwrap_err();
    assert!(
        error.contains("on-request") && error.contains("never"),
        "{error}"
    );
    let error = start_with_permissions(&url, &other, "codex", None, Some("everything"))
        .await
        .unwrap_err();
    assert!(error.contains("danger-full-access"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_status_table_scans_agent_skills() {
    let (_, _, daemon) = start_daemon_with(env!("CARGO_BIN_EXE_wheel-fake-agent"), None).await;
    let state = daemon.state();
    assert!(state.agent_table().iter().all(|a| a.skills.is_empty()));
    let claude = state
        .agent_status(&[])
        .into_iter()
        .find(|a| a.name == "claude")
        .unwrap();
    assert!(claude.skills.iter().any(|s| s.name == "clear"));
}

#[tokio::test(flavor = "multi_thread")]
async fn each_agent_runs_with_its_own_home_and_an_unset_one_is_no_override() {
    let (url, _, daemon) = start_daemon_with(env!("CARGO_BIN_EXE_wheel-fake-agent"), None).await;
    daemon
        .state()
        .setting_unset("agent.codex.home", None, true)
        .unwrap();
    let homes: Vec<_> = daemon
        .state()
        .agent_table()
        .into_iter()
        .map(|a| {
            (
                a.name,
                a.home.map(|h| h.rsplit('/').next().unwrap().to_string()),
            )
        })
        .collect();
    assert_eq!(
        homes,
        [
            ("claude".to_string(), Some("agent-home".to_string())),
            ("codex".to_string(), None),
            ("pi".to_string(), Some("pi-home".to_string())),
        ]
    );
    let mut ws = connect(&url).await;
    let codex = codex_agent(&url).await;
    attach(&mut ws, &codex, 40).await;
    let text = reply(&mut ws, &codex, "show setup").await;
    assert!(
        text.contains("codex_home=- "),
        "no CODEX_HOME override: {text:?}"
    );
    let (_, pane) = space(&url, "/tmp").await;
    let claude = start_agent_as(&url, &pane, None, Some("claude")).await;
    attach(&mut ws, &claude, 40).await;
    let text = reply(&mut ws, &claude, "show setup").await;
    assert!(
        text.contains("config_dir=") && text.contains("/agent-home"),
        "{text:?}"
    );
    daemon.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_pane_streams_a_turn_with_its_home_and_the_brief() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = codex_agent(&url).await;
    assert_eq!(layout(&url).await["spaces"][0]["root"]["harness"], "codex");
    attach(&mut ws, &agent, 40).await;
    let text = reply(&mut ws, &agent, "show setup").await;
    assert!(text.contains("echo: show setup"), "{text:?}");
    assert!(
        text.contains("codex_home=") && text.contains("/codex-home"),
        "CODEX_HOME is the Codex home, not Claude's: {text:?}"
    );
    assert!(text.contains("policy=on-request"), "{text:?}");
    let brief = text.split("brief: ").nth(1).unwrap_or("-");
    assert!(
        !brief.starts_with('-') && !brief.is_empty(),
        "the brief went in: {text:?}"
    );
    // The window it reported fills the pane's context use.
    let status = layout(&url).await;
    assert_eq!(
        status["spaces"][0]["root"]["context"],
        serde_json::json!({"used": 10_000, "size": 200_000}),
        "{status}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_thought_streams_into_the_transcript() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = codex_agent(&url).await;
    attach(&mut ws, &agent, 49).await;
    reply(&mut ws, &agent, "reflect").await;
    let events = attach(&mut ws, &agent, 50).await;
    let thought: String = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Thought { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(thought, "pondering the question");
}

/// An MCP request names the server's host and the call's arguments, a server the first list lacked
/// is asked about and the request sent again with it, and no part of a server's config leaves
/// wheeld.
#[tokio::test(flavor = "multi_thread")]
async fn an_mcp_request_carries_its_server_and_arguments_and_no_secret() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach_and_send(&mut ws, &agent, "mcp ask gmail").await;
    let perm = next_perm(&mut ws).await;
    let sent = serde_json::to_string(&perm).unwrap();
    assert!(!sent.contains("SECRET"), "{sent}");
    let mcp = perm.why.mcp.expect("an MCP request says what it calls");
    assert_eq!((mcp.server.as_str(), mcp.host.as_deref(), mcp.read_only), ("claude.ai Gmail", Some("gmailmcp.googleapis.com"), true));
    assert_eq!(mcp.args.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["query", "page_size", "include_trash"]);
    send(&mut ws, ClientMsg::PermAnswer { req: Some(70), id: perm.id, choice: "allow".into() }).await;
    turn_text(&mut ws).await;

    send(&mut ws, ClientMsg::AgentSend { req: Some(71), agent: agent.clone(), text: "mcp ask late".into() }).await;
    let first = next_perm(&mut ws).await;
    let second = next_perm(&mut ws).await;
    assert_eq!(first.id, second.id);
    assert_eq!(first.why.mcp.unwrap().host, None, "the card is not held back for the list");
    assert_eq!(second.why.mcp.unwrap().host.as_deref(), Some("late.example.invalid"));
}

/// A request announced again with its server's facts is one permission event to hooks, while a
/// client receives both (wheel-d63m4).
#[tokio::test(flavor = "multi_thread")]
async fn a_request_announced_again_runs_a_permission_hook_once() {
    let (url, _, daemon) = start_daemon_with(env!("CARGO_BIN_EXE_wheel-fake-agent"), None).await;
    let machine = daemon.state().machine_file();
    let log = machine.parent().unwrap().join("once.log");
    let _ = std::fs::remove_file(&log);
    let mut toml = std::fs::read_to_string(&machine).unwrap_or_default();
    toml.push_str("\n[[hook]]\non = [\"permission\", \"turn_end\"]\nrun = '{ tr -d \"\\n\"; echo; } >> once.log'\n");
    std::fs::write(&machine, toml).unwrap();
    let (_, pane) = space(&url, "/tmp").await;
    let agent = start_agent(&url, &pane, Some("hello")).await;
    hook_logged(&log, "turn_end", &agent).await;
    std::fs::write(&log, "").unwrap();
    let mut ws = connect(&url).await;
    attach_and_send(&mut ws, &agent, "mcp ask late").await;
    let first = next_perm(&mut ws).await;
    assert_eq!(next_perm(&mut ws).await.id, first.id, "the client gets the updated card");
    send(&mut ws, ClientMsg::PermAnswer { req: Some(70), id: first.id.clone(), choice: "allow".into() }).await;
    // One hook runs its events in order, so every permission run is logged before the turn's end.
    hook_logged(&log, "turn_end", &agent).await;
    let asked = std::fs::read_to_string(&log).unwrap().lines().filter(|l| l.contains("\"permission\"")).count();
    assert_eq!(asked, 1);
}

/// A Claude Code request with no suggestion still offers Always allow, with a rule Wheel builds for
/// the command's first word; the agent's reason, decision reason and blocked path reach the card.
#[tokio::test(flavor = "multi_thread")]
async fn a_claude_request_carries_why_and_offers_always_allow_without_a_suggestion() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach_and_send(&mut ws, &agent, "permission described nosuggest twice").await;
    let perm = next_perm(&mut ws).await;
    assert_eq!(perm.title, "rm -rf build");
    let offered: Vec<&str> = perm.options.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(offered, ["allow", "allow_always", "deny"]);
    assert_eq!(
        perm.why.reason.as_deref(),
        Some("Remove the build output so the next build starts clean")
    );
    assert_eq!(
        perm.why.decision_reason.as_deref(),
        Some("Bash commands need approval in this mode")
    );
    assert_eq!(perm.why.blocked_path.as_deref(), Some("/work/build"));
    assert_eq!(perm.why.always_rule.as_deref(), Some("Bash(rm:*)"));
    assert_eq!(perm.why.trigger.as_deref(), Some("hook"));
    assert_eq!(perm.why.hook_event.as_deref(), Some("PreToolUse"));
    assert_eq!(perm.why.hook_source.as_deref(), Some("settings"));
    assert_eq!(perm.why.subagent.as_deref(), Some("sub-1"));
    assert!(perm.why.edit.is_none(), "a Bash request carries no file change");
    send(
        &mut ws,
        ClientMsg::PermAnswer {
            req: Some(70),
            id: perm.id,
            choice: "allow_always".into(),
        },
    )
    .await;
    // The rule covers the turn's second `rm`, which is never asked.
    let text = turn_text(&mut ws).await;
    assert!(text.contains("permission: allow always"), "{text:?}");
    assert!(text.contains("permission again: skipped"), "{text:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_command_approval_shows_a_card_and_the_answer_resolves_it() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = codex_agent(&url).await;
    attach_and_send(&mut ws, &agent, "permission").await;
    let perm = next_perm(&mut ws).await;
    assert_eq!(perm.agent, agent);
    assert_eq!(perm.title, "rm -rf build");
    assert_eq!(perm.tool_call.as_deref(), Some("call-1"));
    let offered: Vec<&str> = perm.options.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(offered, ["allow", "allow_always", "deny"]);
    assert_eq!(perm.why.reason.as_deref(), Some("Remove the build output"));
    send(
        &mut ws,
        ClientMsg::PermAnswer {
            req: Some(60),
            id: perm.id.clone(),
            choice: "allow".into(),
        },
    )
    .await;
    let text = turn_text(&mut ws).await;
    assert!(text.contains("permission: accept"), "{text:?}");
    let events = attach(&mut ws, &agent, 61).await;
    assert!(
        events.iter().any(|e| matches!(e, AgentEvent::ToolUpdate { id, status: Some(s), .. } if id == "call-1" && s == "completed")),
        "{events:?}"
    );

    // A denial reaches Codex as a decline, and its tool call fails.
    send(
        &mut ws,
        ClientMsg::AgentSend {
            agent: agent.clone(),
            req: Some(62),
            text: "permission again".into(),
        },
    )
    .await;
    let perm = next_perm(&mut ws).await;
    send(
        &mut ws,
        ClientMsg::PermAnswer {
            req: Some(63),
            id: perm.id,
            choice: "deny".into(),
        },
    )
    .await;
    let text = turn_text(&mut ws).await;
    assert!(text.contains("permission: decline"), "{text:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_file_change_approval_names_the_files_and_can_last_the_chat_session() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = codex_agent(&url).await;
    attach_and_send(&mut ws, &agent, "edit").await;
    let perm = next_perm(&mut ws).await;
    assert_eq!(perm.title, "Edit src/a.rs");
    assert_eq!(perm.options.iter().find(|o| o.id == "allow_always").unwrap().name, "Allow for this chat");
    assert!(perm.why.always_rule.is_none());
    send(
        &mut ws,
        ClientMsg::PermAnswer {
            req: Some(70),
            id: perm.id,
            choice: "allow_always".into(),
        },
    )
    .await;
    let text = turn_text(&mut ws).await;
    assert!(text.contains("edit: acceptForSession"), "{text:?}");
    let events = attach(&mut ws, &agent, 71).await;
    assert!(
        events.iter().any(|e| matches!(e, AgentEvent::ToolCall { id, tool_kind, content, .. } if id == "call-2" && tool_kind == "edit" && !content.is_empty())),
        "the call carries its diff: {events:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_interrupts_a_codex_turn() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = codex_agent(&url).await;
    attach_and_send(&mut ws, &agent, "work slowly").await;
    until_turn_start(&mut ws, 1).await;
    send(
        &mut ws,
        ClientMsg::AgentCancel {
            req: Some(80),
            agent: agent.clone(),
        },
    )
    .await;
    loop {
        match recv(&mut ws).await {
            ServerMsg::Agent { event, .. } => {
                if let AgentEvent::TurnEnd { stop_reason, .. } = event.event {
                    assert_eq!(stop_reason, "cancelled");
                    break;
                }
            }
            ServerMsg::Error { message, .. } => panic!("{message}"),
            _ => {}
        }
    }
    // The agent takes the next turn.
    let text = reply(&mut ws, &agent, "after").await;
    assert_eq!(text, "echo: after");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_approval_policy_is_an_independent_codex_thread_control() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = codex_agent(&url).await;
    let options = config_of(&mut ws, &agent, 90).await;
    assert_eq!(current(&options, "mode"), "on-request");
    attach(&mut ws, &agent, 89).await;
    config_set_refused(&mut ws, &agent, 91, "mode", "yolo", "does not take yolo").await;
    send_config_set(&mut ws, &agent, 92, "mode", "never").await;
    loop {
        match recv(&mut ws).await {
            ServerMsg::Ok { req: 92 } => break,
            ServerMsg::Error { message, .. } => panic!("{message}"),
            _ => {}
        }
    }
    let text = reply(&mut ws, &agent, "show setup").await;
    assert!(text.contains("policy=never"), "{text:?}");
}

/// A daemon on a state file in `dir` with a Codex pane that has answered `first task`; returns
/// its url, the agent and the thread id the pane saved. The daemon stops before this returns.
async fn codex_pane_that_answered(dir: &std::path::Path) -> (String, String) {
    let state_file = dir.join("spaces.json");
    let fake = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let (url, _, daemon) = start_daemon_with(fake, Some(state_file.clone())).await;
    let (_, pane) = space(&url, "/tmp").await;
    let agent = start_agent_as(&url, &pane, Some("first task"), Some("codex")).await;
    let mut ws = connect(&url).await;
    transcript_when(&mut ws, &agent, |events| {
        events.contains(&AgentEvent::TurnEnd {
            turn: 1,
            stop_reason: "end_turn".into(),
        })
    })
    .await;
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    let thread = saved["spaces"][0]["root"]["conversation"]
        .as_str()
        .expect("the pane saved Codex's thread id")
        .to_string();
    drop(ws);
    daemon.abort();
    tokio::time::sleep(Duration::from_millis(300)).await;
    (agent, thread)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_daemon_resumes_the_codex_panes_thread() {
    let dir = Scratch::new("codex-resume");
    let (agent, thread) = codex_pane_that_answered(&dir.0).await;
    let (url, _, _) = start_daemon_with(
        env!("CARGO_BIN_EXE_wheel-fake-agent"),
        Some(dir.0.join("spaces.json")),
    )
    .await;
    let mut ws = connect(&url).await;
    // The thread's turns are the transcript.
    let events = transcript_when(&mut ws, &agent, |events| events.len() >= 4).await;
    assert_eq!(
        events,
        [
            AgentEvent::User {
                turn: 1,
                text: "first task".into()
            },
            AgentEvent::TurnStart { turn: 1 },
            AgentEvent::Text {
                text: "echo: first task".into()
            },
            AgentEvent::TurnEnd {
                turn: 1,
                stop_reason: "end_turn".into()
            },
        ],
        "{events:?}"
    );
    // The next turn runs in the same thread.
    let text = reply(&mut ws, &agent, "show setup").await;
    assert!(text.contains(&format!("thread={thread}")), "{text:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_thread_that_is_gone_leaves_only_the_notice_and_saves_the_new_one() {
    let dir = Scratch::new("codex-lost");
    let (agent, thread) = codex_pane_that_answered(&dir.0).await;
    std::fs::remove_dir_all(dir.0.join("codex-home").join("sessions")).unwrap();
    let (url, _, _) = start_daemon_with(
        env!("CARGO_BIN_EXE_wheel-fake-agent"),
        Some(dir.0.join("spaces.json")),
    )
    .await;
    let mut ws = connect(&url).await;
    let (notice, events) = notice_when_up(&mut ws, &agent).await;
    assert_eq!(notice, wheel_proto::AGENT_NOT_REOPENED);
    assert_eq!(events, []);
    // A new thread runs the agent, and the pane saves it in place of the one that is gone.
    let text = reply(&mut ws, &agent, "show setup").await;
    assert!(!text.contains(&format!("thread={thread}")), "{text:?}");
    let now = saved_in_place_of(&dir.0.join("spaces.json"), &thread).await;
    assert!(
        now.as_ref().is_some_and(|id| id != &thread),
        "the pane still holds the dead thread {thread}: {now:?}"
    );
}

async fn pi_agent(url: &str) -> String {
    let (_, pane) = space(url, "/tmp").await;
    start_agent_as(url, &pane, None, Some("pi")).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pi_pane_streams_a_turn_with_its_home_the_brief_and_its_thinking_level() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = pi_agent(&url).await;
    assert_eq!(layout(&url).await["spaces"][0]["root"]["harness"], "pi");
    let options = config_of(&mut ws, &agent, 90).await;
    assert_eq!(current(&options, "thinking"), "medium");
    attach(&mut ws, &agent, 89).await;
    config_set_refused(&mut ws, &agent, 91, "thinking", "max", "does not take max").await;
    send_config_set(&mut ws, &agent, 92, "thinking", "low").await;
    loop {
        match recv(&mut ws).await {
            ServerMsg::Ok { req: 92 } => break,
            ServerMsg::Error { message, .. } => panic!("{message}"),
            _ => {}
        }
    }
    let text = reply(&mut ws, &agent, "show setup").await;
    assert!(text.contains("echo: show setup"), "{text:?}");
    assert!(
        text.contains("pi_home=") && text.contains("/pi-home"),
        "PI_CODING_AGENT_DIR is pi's home: {text:?}"
    );
    assert!(text.contains("thinking=low"), "{text:?}");
    let brief = text.split("brief: ").nth(1).unwrap_or("-");
    assert!(!brief.starts_with('-'), "the brief went in: {text:?}");
    // The stats pi reported after the turn fill the pane's context use.
    let status = layout(&url).await;
    assert_eq!(
        status["spaces"][0]["root"]["context"],
        serde_json::json!({"used": 10_000, "size": 200_000}),
        "{status}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pi_extension_dialog_shows_a_card_and_the_answer_reaches_pi() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = pi_agent(&url).await;
    attach_and_send(&mut ws, &agent, "permission").await;
    let perm = next_perm(&mut ws).await;
    assert_eq!(perm.agent, agent);
    assert_eq!(perm.title, "Allow rm -rf build?");
    let offered: Vec<&str> = perm.options.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(offered, ["Yes", "No", "Dismiss"]);
    send(
        &mut ws,
        ClientMsg::PermAnswer {
            req: Some(60),
            id: perm.id.clone(),
            choice: "0".into(),
        },
    )
    .await;
    let text = turn_text(&mut ws).await;
    assert!(text.contains("permission: Yes"), "{text:?}");
    let events = attach(&mut ws, &agent, 61).await;
    assert!(
        events.iter().any(|e| matches!(e, AgentEvent::ToolUpdate { id, status: Some(s), .. } if id == "call-1" && s == "completed")),
        "{events:?}"
    );
    // `deny` picks the way out, which pi reads as a cancelled dialog.
    send(
        &mut ws,
        ClientMsg::AgentSend {
            req: Some(62),
            agent: agent.clone(),
            text: "permission".into(),
        },
    )
    .await;
    let perm = next_perm(&mut ws).await;
    send(
        &mut ws,
        ClientMsg::PermAnswer {
            req: Some(63),
            id: perm.id.clone(),
            choice: "deny".into(),
        },
    )
    .await;
    let text = turn_text(&mut ws).await;
    assert!(text.contains("permission: cancelled"), "{text:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_aborts_a_pi_turn_and_a_failed_reply_fails_it() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = pi_agent(&url).await;
    attach_and_send(&mut ws, &agent, "work slowly").await;
    until_turn_start(&mut ws, 1).await;
    send(
        &mut ws,
        ClientMsg::AgentCancel {
            req: Some(80),
            agent: agent.clone(),
        },
    )
    .await;
    loop {
        match recv(&mut ws).await {
            ServerMsg::Agent { event, .. } => match event.event {
                AgentEvent::TurnEnd { stop_reason, .. } => {
                    assert_eq!(stop_reason, "cancelled");
                    break;
                }
                AgentEvent::Error { message, .. } => panic!("{message}"),
                _ => {}
            },
            ServerMsg::Error { message, .. } => panic!("{message}"),
            _ => {}
        }
    }
    // pi keeps a cancelled prompt, so it stays in the transcript.
    let events = attach(&mut connect(&url).await, &agent, 82).await;
    assert!(events.iter().any(|e| matches!(e, AgentEvent::User { text, .. } if text == "work slowly")), "{events:?}");
    let text = reply(&mut ws, &agent, "after").await;
    assert_eq!(text, "echo: after");
    send(
        &mut ws,
        ClientMsg::AgentSend {
            req: Some(81),
            agent: agent.clone(),
            text: "fail now".into(),
        },
    )
    .await;
    loop {
        match recv(&mut ws).await {
            ServerMsg::Agent { event, .. } => match event.event {
                AgentEvent::Error { turn, message } => {
                    assert!(turn.is_some());
                    assert_eq!(message, "429 rate limited");
                    break;
                }
                AgentEvent::TurnEnd { stop_reason, .. } => {
                    panic!("the failed reply ended as {stop_reason}")
                }
                _ => {}
            },
            ServerMsg::Error { message, .. } => panic!("{message}"),
            _ => {}
        }
    }
}

/// A daemon whose pi pane answered its first task, stopped; returns the agent and its id.
async fn pi_pane_that_answered(dir: &std::path::Path) -> (String, String) {
    let state_file = dir.join("spaces.json");
    let fake = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let (url, _, daemon) = start_daemon_with(fake, Some(state_file.clone())).await;
    let (_, pane) = space(&url, "/tmp").await;
    let agent = start_agent_as(&url, &pane, Some("first task"), Some("pi")).await;
    let mut ws = connect(&url).await;
    transcript_when(&mut ws, &agent, |events| {
        events.contains(&AgentEvent::TurnEnd {
            turn: 1,
            stop_reason: "end_turn".into(),
        })
    })
    .await;
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    let id = saved["spaces"][0]["root"]["conversation"]
        .as_str()
        .expect("the pane saved pi's agent id")
        .to_string();
    drop(ws);
    daemon.abort();
    tokio::time::sleep(Duration::from_millis(300)).await;
    (agent, id)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_daemon_resumes_the_pi_panes_agent() {
    let dir = Scratch::new("pi-resume");
    let (agent, id) = pi_pane_that_answered(&dir.0).await;
    let (url, _, _) = start_daemon_with(
        env!("CARGO_BIN_EXE_wheel-fake-agent"),
        Some(dir.0.join("spaces.json")),
    )
    .await;
    let mut ws = connect(&url).await;
    let events = transcript_when(&mut ws, &agent, |events| events.len() >= 4).await;
    assert_eq!(
        events,
        [
            AgentEvent::User {
                turn: 1,
                text: "first task".into()
            },
            AgentEvent::TurnStart { turn: 1 },
            AgentEvent::Text {
                text: "echo: first task".into()
            },
            AgentEvent::TurnEnd {
                turn: 1,
                stop_reason: "end_turn".into()
            },
        ],
        "{events:?}"
    );
    let text = reply(&mut ws, &agent, "show setup").await;
    assert!(text.contains(&format!("session={id}")), "{text:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resumed_pi_pane_shows_its_context_before_a_new_turn_and_compaction_clears_it() {
    let dir = Scratch::new("pi-context");
    let (agent, _) = pi_pane_that_answered(&dir.0).await;
    // The figure the pane saved is stale; only pi's own stats can say 10,000.
    let state_file = dir.0.join("spaces.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    saved["spaces"][0]["root"]["context"] = serde_json::json!({"used": 1, "size": 200_000});
    std::fs::write(&state_file, saved.to_string()).unwrap();
    let (url, _, _) =
        start_daemon_with(env!("CARGO_BIN_EXE_wheel-fake-agent"), Some(state_file)).await;
    let mut ws = connect(&url).await;
    transcript_when(&mut ws, &agent, |events| events.len() >= 4).await;
    assert_eq!(
        attached_context(&mut ws, &agent, 600).await,
        Some(wheel_proto::ContextUse {
            used: 10_000,
            size: 200_000
        })
    );

    // pi has no token count right after a compaction, and the shown figure goes.
    reply(&mut ws, &agent, "context compacted").await;
    assert_eq!(attached_context(&mut ws, &agent, 601).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pi_session_that_is_gone_leaves_only_the_notice_and_saves_the_new_one() {
    let dir = Scratch::new("pi-lost");
    let (agent, id) = pi_pane_that_answered(&dir.0).await;
    std::fs::remove_dir_all(dir.0.join("pi-home").join("sessions")).unwrap();
    let (url, _, _) = start_daemon_with(
        env!("CARGO_BIN_EXE_wheel-fake-agent"),
        Some(dir.0.join("spaces.json")),
    )
    .await;
    let mut ws = connect(&url).await;
    let (notice, events) = notice_when_up(&mut ws, &agent).await;
    assert_eq!(notice, wheel_proto::AGENT_NOT_REOPENED);
    assert_eq!(events, []);
    let text = reply(&mut ws, &agent, "show setup").await;
    assert!(!text.contains(&format!("session={id}")), "{text:?}");
    // The pane saves the new session in place of the one that is gone.
    let now = saved_in_place_of(&dir.0.join("spaces.json"), &id).await;
    assert!(
        now.as_ref().is_some_and(|saved| saved != &id),
        "the pane still holds the dead session {id}: {now:?}"
    );
}

/// Read `status_changed` messages from `ws` until one for `pane` carries `want`; every message read
/// on the way is appended to `seen`.
async fn status_until(
    ws: &mut Ws,
    pane: &str,
    want: Option<wheel_proto::PaneStatus>,
    seen: &mut Vec<(
        Option<String>,
        Option<wheel_proto::PaneStatus>,
        Option<wheel_proto::PaneStatus>,
    )>,
) {
    loop {
        if let ServerMsg::StatusChanged {
            pane: changed,
            status,
            space_status,
            ..
        } = recv(ws).await
        {
            let hit = changed.as_deref() == Some(pane) && status == want;
            seen.push((changed, status, space_status));
            if hit {
                return;
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pane_and_its_space_follow_the_agent_through_a_permission_request() {
    use wheel_proto::PaneStatus::{Idle, NeedsYou, Working};
    let url = start_daemon().await;
    let mut watcher = connect(&url).await;
    let (pane, agent) = agent_pane(&url, None).await;
    let mut seen = Vec::new();
    status_until(&mut watcher, &pane, Some(Idle), &mut seen).await;
    seen.clear();

    // A status is computed from what the agent is doing when wheeld gets to it, so the command
    // stays running until the watcher has seen it.
    let finish = std::env::temp_dir().join(format!("wheel-agents-finish-{}", std::process::id()));
    let _ = std::fs::remove_file(&finish);
    let mut asker = connect(&url).await;
    send(
        &mut asker,
        ClientMsg::AgentSend {
            agent: agent.clone(),
            req: Some(2),
            text: format!("needs permission\nfinish when {}", finish.display()),
        },
    )
    .await;
    status_until(
        &mut watcher,
        &pane,
        Some(NeedsYou {
            waiting: 1,
            reason: None,
        }),
        &mut seen,
    )
    .await;
    // The listing says the same as the broadcast.
    let listed = layout(&url).await;
    assert_eq!(
        listed["spaces"][0]["root"]["status"],
        serde_json::json!({"kind": "needs_you", "waiting": 1}),
        "{listed}"
    );
    assert_eq!(
        listed["spaces"][0]["status"],
        serde_json::json!({"kind": "needs_you", "waiting": 1}),
        "{listed}"
    );
    let perm = state_perm(&url).await;
    send(
        &mut asker,
        ClientMsg::PermAnswer {
            req: Some(3),
            id: perm,
            choice: "allow".into(),
        },
    )
    .await;
    status_until(&mut watcher, &pane, Some(Working { progress: None, note: Some("rm -rf build".into()), phase: Some("run".into()) }), &mut seen).await;
    std::fs::write(&finish, "").unwrap();
    // No client shows the pane, so the finished turn is done, not idle.
    status_until(&mut watcher, &pane, Some(wheel_proto::PaneStatus::Done), &mut seen).await;

    let _ = std::fs::remove_file(&finish);

    // Every message is a change: none repeats the one before, and the space follows its one pane.
    for pair in seen.windows(2) {
        assert_ne!(pair[0], pair[1], "{seen:?}");
    }
    for (_, status, space_status) in &seen {
        assert_eq!(status, space_status, "{seen:?}");
    }
    // Nothing more arrives for a recompute that gives the same value.
    let quiet = tokio::time::timeout(Duration::from_millis(600), async {
        loop {
            if let ServerMsg::StatusChanged { .. } = recv(&mut watcher).await {
                return;
            }
        }
    })
    .await;
    assert!(
        quiet.is_err(),
        "a status changed again with nothing changing"
    );
}

/// The id of the one permission request waiting, from `status`.
async fn state_perm(url: &str) -> String {
    let mut ws = connect(url).await;
    send(&mut ws, ClientMsg::Status { req: Some(9005) }).await;
    loop {
        if let ServerMsg::Status {
            req: Some(9005),
            perms,
            ..
        } = recv(&mut ws).await
        {
            assert_eq!(perms.len(), 1, "{perms:?}");
            return perms[0].id.clone();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_gives_up_leaves_its_pane_and_space_stopped() {
    let (url, _, _) =
        start_daemon_timed(env!("CARGO_BIN_EXE_wheel-fake-agent"), None, quick()).await;
    let dir = std::env::temp_dir().join(format!("wheel-stopped-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (_, pane) = space(&url, dir.to_str().unwrap()).await;
    std::fs::remove_dir(&dir).unwrap();
    let mut watcher = connect(&url).await;
    pane_start_reply(&url, &pane, "first task").await;
    // The pane is stopped through every restart, and carries the message the agent gave up with.
    let mut reason = None;
    loop {
        match recv(&mut watcher).await {
            ServerMsg::AgentStateChanged {
                state: wheel_proto::AgentState::GaveUp { message, .. },
                ..
            } => {
                let line = message.lines().map(str::trim).find(|l| !l.is_empty());
                reason = Some(line.expect("the agent gave up with no message").to_owned());
            }
            ServerMsg::StatusChanged {
                pane: Some(changed),
                status: Some(wheel_proto::PaneStatus::Stopped { reason: Some(got) }),
                space_status,
                ..
            } if changed == pane && reason.as_ref() == Some(&got) => {
                assert_eq!(
                    space_status,
                    Some(wheel_proto::PaneStatus::Stopped { reason: Some(got) })
                );
                break;
            }
            _ => {}
        }
        // The last restart's failure can carry the same message as giving up, which changes no status.
        if let Some(reason) = &reason {
            let listed = layout(&url).await;
            if listed["spaces"][0]["status"] == serde_json::json!({"kind": "stopped", "reason": reason}) {
                break;
            }
        }
    }
    let reason = reason.expect("the agent gave up");
    let listed = layout(&url).await;
    assert_eq!(
        listed["spaces"][0]["status"],
        serde_json::json!({"kind": "stopped", "reason": reason}),
        "{listed}"
    );
}

/// A broadcast that reaches the connection before an op's `Ok` is still there for the next `recv`.
#[tokio::test]
async fn client_op_keeps_the_broadcasts_it_reads_past() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut server = tokio_tungstenite::accept_async(tcp).await.unwrap();
        server.next().await.unwrap().unwrap();
        for msg in [
            ServerMsg::PermResolved {
                id: "p1".into(),
                choice: "withdrawn".into(),
            },
            ServerMsg::Ok { req: 7 },
        ] {
            let text = serde_json::to_string(&msg).unwrap();
            server.send(Message::Text(text.into())).await.unwrap();
        }
        let _ = server.next().await;
    });
    let mut ws = connect(&format!("ws://{addr}/ws")).await;
    let reply = client_op(&mut ws, 7, ClientMsg::Status { req: Some(7) }).await;
    assert!(matches!(reply, ServerMsg::Ok { req: 7 }), "{reply:?}");
    match recv(&mut ws).await {
        ServerMsg::PermResolved { id, choice } => {
            assert_eq!((id.as_str(), choice.as_str()), ("p1", "withdrawn"));
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relaunched_agent_resumes_the_conversation_it_was_in() {
    let dir = Scratch::new("relaunch-resumes");
    let (url, state_file, agent) = agent_with_store(&dir.0).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 599).await;
    agent_reply(&mut ws, &agent, "first task").await;
    let first = saved_conversation(&state_file).expect("the pane saved its conversation");

    send(
        &mut ws,
        ClientMsg::AgentSend {
            agent: agent.clone(),
            req: Some(600),
            text: "die now".into(),
        },
    )
    .await;
    loop {
        if let ServerMsg::Agent {
            event:
                StampedEvent {
                    event: AgentEvent::Error { turn: None, .. },
                    ..
                },
            ..
        } = recv(&mut ws).await
        {
            break;
        }
    }
    let waited = agent_wait(&mut ws, &agent, common::HANG.as_secs_f64(), 601).await;
    assert!(
        matches!(waited, ServerMsg::AgentWaited { ready: true, .. }),
        "{waited:?}"
    );

    // The relaunched agent is in the same conversation: the saved id is unchanged, the store holds
    // no second conversation, and the transcript holds the first turn once.
    assert_eq!(saved_conversation(&state_file), Some(first.clone()));
    let listed = conversations_of(&mut ws, &agent, 602).await;
    assert_eq!(
        listed.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
        [first],
        "{listed:?}"
    );
    let events = attach(&mut ws, &agent, 603).await;
    let firsts = events
        .iter()
        .filter(|e| matches!(e, AgentEvent::User { text, .. } if text == "first task"))
        .count();
    assert_eq!(firsts, 1, "{events:?}");
    agent_reply(&mut ws, &agent, "back again").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn status_names_a_new_agents_conversation_before_its_first_message() {
    let dir = Scratch::new("agent-listed-conversation");
    let (url, state_file, _agent) = agent_with_store(&dir.0).await;
    let listed = layout(&url).await["spaces"][0]["root"]["conversation"]
        .as_str()
        .map(ToString::to_string);
    assert!(listed.is_some(), "status names the conversation the agent is in");
    assert_eq!(saved_conversation(&state_file), None, "nothing is saved before a turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clear_empties_the_transcript_and_the_pane_saves_the_new_conversation_once_it_has_a_turn()
{
    let dir = Scratch::new("agent-clear");
    let (url, state_file, agent) = agent_with_store(&dir.0).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 700).await;
    agent_reply(&mut ws, &agent, "before the clear").await;
    let first = saved_conversation(&state_file).expect("the pane saved its conversation");

    send(
        &mut ws,
        ClientMsg::AgentSend {
            agent: agent.clone(),
            req: Some(701),
            text: "/clear".into(),
        },
    )
    .await;
    // `agent_wait` only says the agent process is ready, which it is while the `/clear` is
    // still in flight, so poll for the reset itself: an empty transcript and no saved conversation.
    let mut req = 702;
    let mut tries = 0;
    loop {
        let events = attach(&mut ws, &agent, req).await;
        req += 1;
        let emptied = !events
            .iter()
            .any(|e| matches!(e, AgentEvent::User { .. } | AgentEvent::Text { .. }));
        // Nothing is on disk for the new conversation yet, so the pane saves none.
        if emptied && saved_conversation(&state_file).is_none() {
            break;
        }
        tries += 1;
        assert!(
            tries < 300,
            "the clear never emptied the transcript or the saved conversation: {events:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    // Nothing is saved yet, but the listing already names the conversation the agent is in, so
    // a reader polling `status` for the new id sees it before the first prompt.
    let listed = layout(&url).await["spaces"][0]["root"]["conversation"]
        .as_str()
        .map(ToString::to_string)
        .expect("the listing names the fresh conversation");
    assert_ne!(listed, first);

    agent_reply(&mut ws, &agent, "after the clear").await;
    let second = saved_conversation(&state_file).expect("the new conversation is saved");
    assert_ne!(second, first);
    assert_eq!(second, listed, "the saved id is the one the listing named");
    // The saved id is the one the agent wrote its transcript under, so a restart can reopen it.
    let held = conversations_of(&mut ws, &agent, 900).await;
    assert!(
        held.iter().any(|c| c.id == second),
        "the saved conversation {second} is not in the store: {held:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_is_told_which_slash_commands_the_agent_accepts_before_any_message() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach(&mut ws, &agent, 799).await;

    let mut late = connect(&url).await;
    send(
        &mut late,
        ClientMsg::AgentAttach {
            req: Some(800),
            agent: agent.clone(),
        },
    )
    .await;
    loop {
        if let ServerMsg::AgentCommands { agent, commands } = recv(&mut late).await {
            assert_eq!(agent, agent);
            assert_eq!(commands, ["clear", "compact", "review"]);
            return;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_commands_output_shows_as_a_text_row() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach(&mut ws, &agent, 810).await;
    assert_eq!(reply(&mut ws, &agent, "/compact").await, "Compacted");
}

#[tokio::test(flavor = "multi_thread")]
async fn pane_start_runs_the_agent_on_the_model_asked_for_and_status_shows_it() {
    let fake = env!("CARGO_BIN_EXE_wheel-fake-agent");
    // The product's restart backoff, so a refusal that went through it would take 15 s.
    let (url, _, daemon) = start_daemon_with(fake, None).await;
    let (_, pane) = space(&url, "/tmp").await;
    let mut ws = connect(&url).await;
    let started = client_op(
        &mut ws,
        9320,
        ClientMsg::PaneStart {
            req: Some(9320),
            pane: pane.clone(),
            kind: StartKind::Agent,
            message: None,
            agent: Some("claude".into()),
            model: Some("sonnet".into()),
            permission_mode: None,
            sandbox: None,
            dir: None,
        },
    )
    .await;
    let ServerMsg::Started {
        agent: Some(agent),
        ..
    } = started
    else {
        panic!("{started:?}");
    };
    // The process got the flag, and the listing reads the model back from the agent.
    attach(&mut ws, &agent, 40).await;
    let text = reply(&mut ws, &agent, "show model").await;
    assert!(text.contains("model: sonnet"), "{text:?}");
    assert_eq!(layout(&url).await["spaces"][0]["root"]["model"], "sonnet");

    // A model the agent does not offer fails the start at once with the agent's reason, and the
    // pane that was started with it keeps no agent.
    let (_, other) = space(&url, "/tmp").await;
    send(
        &mut ws,
        ClientMsg::PaneStart {
            req: Some(9321),
            pane: other,
            kind: StartKind::Agent,
            message: None,
            agent: Some("claude".into()),
            model: Some("no-such-model".into()),
            permission_mode: None,
            sandbox: None,
            dir: None,
        },
    )
    .await;
    loop {
        match recv(&mut ws).await {
            ServerMsg::Error { req: Some(9321), message, .. } => {
                assert!(message.contains("does not know the model no-such-model"), "{message}");
                assert!(!message.contains("gave up after"), "a refusal is not retried: {message}");
                break;
            }
            reply @ ServerMsg::Started { req: 9321, .. } => panic!("the start was not refused: {reply:?}"),
            _ => {}
        }
    }
    // Codex is asked for its model list first, so an unknown one fails the start too, and a
    // known one shows in the listing.
    let (_, third) = space(&url, "/tmp").await;
    send(
        &mut ws,
        ClientMsg::PaneStart {
            req: Some(9322),
            pane: third.clone(),
            kind: StartKind::Agent,
            message: None,
            agent: Some("codex".into()),
            model: Some("no-such-model".into()),
            permission_mode: None,
            sandbox: None,
            dir: None,
        },
    )
    .await;
    loop {
        match recv(&mut ws).await {
            ServerMsg::Error { req: Some(9322), message, .. } => {
                assert!(message.contains("does not know the model no-such-model"), "{message}");
                assert!(!message.contains("gave up after"), "a refusal is not retried: {message}");
                break;
            }
            reply @ ServerMsg::Started { req: 9322, .. } => panic!("the start was not refused: {reply:?}"),
            _ => {}
        }
    }
    let started = client_op(
        &mut ws,
        9323,
        ClientMsg::PaneStart {
            req: Some(9323),
            pane: third,
            kind: StartKind::Agent,
            message: None,
            agent: Some("codex".into()),
            model: Some("fake-codex-mini".into()),
            permission_mode: None,
            sandbox: None,
            dir: None,
        },
    )
    .await;
    assert!(matches!(started, ServerMsg::Started { .. }), "{started:?}");
    let spaces = layout(&url).await;
    let models: Vec<&str> = spaces["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["root"]["model"].as_str())
        .collect();
    assert!(models.contains(&"fake-codex-mini"), "{models:?}");
    daemon.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_agent_pane_restarts_in_the_approval_policy_a_person_chose() {
    let dir = Scratch::new("codex-pane-keeps-policy");
    let state_file = dir.0.join("spaces.json");
    let fake = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let (url, _, first) = start_daemon_with(fake, Some(state_file.clone())).await;
    let (_, pane) = space(&url, "/tmp").await;
    let mut ws = connect(&url).await;
    let started = client_op(
        &mut ws,
        9340,
        ClientMsg::PaneStart {
            req: Some(9340),
            pane,
            kind: StartKind::Agent,
            message: None,
            agent: Some("codex".into()),
            model: None,
            permission_mode: None,
            sandbox: None,
            dir: None,
        },
    )
    .await;
    assert!(matches!(started, ServerMsg::Started { .. }), "{started:?}");
    let agent = layout(&url).await["spaces"][0]["root"]["agent"]
        .as_str()
        .unwrap()
        .to_string();
    attach(&mut ws, &agent, 41).await;
    send_config_set(&mut ws, &agent, 42, "mode", "never").await;
    let mut saved = serde_json::Value::Null;
    for _ in common::until_hung() {
        tokio::time::sleep(Duration::from_millis(100)).await;
        saved = serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
        if saved["spaces"][0]["root"]["permission_mode"] == "never" {
            break;
        }
    }
    assert_eq!(saved["spaces"][0]["root"]["permission_mode"], "never", "{saved}");
    first.abort();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (url, _, second) = start_daemon_with(fake, Some(state_file)).await;
    let mut ws = connect(&url).await;
    let agent = layout(&url).await["spaces"][0]["root"]["agent"]
        .as_str()
        .unwrap()
        .to_string();
    attach(&mut ws, &agent, 43).await;
    let text = reply(&mut ws, &agent, "show setup").await;
    assert!(text.contains("policy=never"), "{text:?}");
    second.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_pane_runs_on_its_model_again_after_a_restart() {
    let dir = Scratch::new("agent-pane-keeps-model");
    let state_file = dir.0.join("spaces.json");
    let fake = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let (url, _, first) = start_daemon_with(fake, Some(state_file.clone())).await;
    let (_, pane) = space(&url, "/tmp").await;
    let mut ws = connect(&url).await;
    let started = client_op(
        &mut ws,
        9330,
        ClientMsg::PaneStart {
            req: Some(9330),
            pane,
            kind: StartKind::Agent,
            message: None,
            agent: Some("claude".into()),
            model: Some("haiku".into()),
            permission_mode: None,
            sandbox: None,
            dir: None,
        },
    )
    .await;
    assert!(matches!(started, ServerMsg::Started { .. }), "{started:?}");
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    assert_eq!(saved["spaces"][0]["root"]["model"], "haiku");
    first.abort();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (url, _, second) = start_daemon_with(fake, Some(state_file)).await;
    let mut ws = connect(&url).await;
    let agent = layout(&url).await["spaces"][0]["root"]["agent"]
        .as_str()
        .unwrap()
        .to_string();
    attach(&mut ws, &agent, 40).await;
    let text = reply(&mut ws, &agent, "show model").await;
    assert!(text.contains("model: haiku"), "{text:?}");
    second.abort();
}

#[tokio::test]
async fn a_text_block_whose_stream_events_fell_short_still_arrives_whole_before_the_tool_call() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach_and_send(&mut ws, &agent, "write mid-turn").await;
    turn_text(&mut ws).await;

    let events = attach(&mut connect(&url).await, &agent, 3).await;
    let shape: Vec<String> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Text { text } => Some(format!("text {}", text.len())),
            AgentEvent::ToolCall { id, .. } => Some(format!("tool {id}")),
            _ => None,
        })
        .collect();
    assert_eq!(shape, ["text 4000", "tool call-7", "text 13"], "{events:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn each_kind_of_tool_call_arrives_with_its_kind_and_a_described_command_keeps_its_text() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach_and_send(&mut ws, &agent, "show tools").await;
    turn_text(&mut ws).await;

    let events = attach(&mut connect(&url).await, &agent, 3).await;
    let calls: Vec<(String, String, Option<String>)> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolCall {
                title,
                tool_kind,
                detail,
                ..
            } => Some((title.clone(), tool_kind.clone(), detail.clone())),
            _ => None,
        })
        .collect();
    let line = |title: &str, kind: &str, detail: Option<&str>| {
        (title.to_string(), kind.to_string(), detail.map(String::from))
    };
    assert_eq!(
        calls,
        [
            line("Read src/model.go", "read", None),
            line("grep addSuggestions in src/model_test.go", "search", None),
            line("Find **/*.go", "search", None),
            line("Edit src/styles.go", "edit", None),
            line("Write src/new.go", "edit", None),
            line("Run the parser's tests", "execute", Some("cargo test -p parser")),
            line("make build", "execute", None),
            line("Fetch https://example.com/doc", "fetch", None),
            line("Skill implement", "skill", None),
            line("Survey the parser", "subagent", None),
            line("mcp__github__list_issues", "mcp", None),
        ],
        "{events:?}"
    );
    assert!(
        events.iter().any(|e| matches!(e, AgentEvent::ToolUpdate { status: Some(s), .. } if s == "failed")),
        "the failed command reports failed: {events:?}"
    );
}

#[tokio::test]
async fn a_text_block_rewritten_after_streaming_is_revised_once_not_appended() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach_and_send(&mut ws, &agent, "write rewritten").await;
    let mut live = Vec::new();
    loop {
        if let ServerMsg::Agent { event, .. } = recv(&mut ws).await {
            let end = matches!(event.event, AgentEvent::TurnEnd { .. });
            live.push(event.event);
            if end {
                break;
            }
        }
    }
    let revised: Vec<_> = live
        .iter()
        .filter(|e| matches!(e, AgentEvent::TextRevised { .. }))
        .collect();
    assert_eq!(
        revised,
        [&AgentEvent::TextRevised {
            streamed: "See a.rs, then go.".into(),
            text: "See /w/a.rs , then go.".into(),
        }],
        "{live:?}"
    );

    let events = attach(&mut connect(&url).await, &agent, 3).await;
    let texts: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["See /w/a.rs , then go."], "{events:?}");
}

#[tokio::test]
async fn a_chat_agent_sees_the_spaces_artifacts_in_its_brief_up_to_twenty() {
    let (url, _, _daemon) = start_daemon_with(env!("CARGO_BIN_EXE_wheel-fake-agent"), None).await;
    let dir = std::env::temp_dir().join(format!("wheel-brief-artifacts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (_, pane) = space(&url, &dir.to_string_lossy()).await;
    let mut ws = connect(&url).await;
    for name in ["alpha", "bravo"] {
        artifact_reply(&mut ws, lived(name, None, None))
            .await
            .unwrap();
    }
    let setup = |agent: String| {
        let url = url.clone();
        async move {
            let mut ws = connect(&url).await;
            send(
                &mut ws,
                ClientMsg::AgentAttach {
                    req: Some(1),
                    agent: agent.clone(),
                },
            )
            .await;
            while !matches!(
                recv(&mut ws).await,
                ServerMsg::AgentAttached { req: Some(1), .. }
            ) {}
            send(
                &mut ws,
                ClientMsg::AgentSend {
                    agent,
                    req: Some(2),
                    text: "show setup".into(),
                },
            )
            .await;
            turn_text(&mut ws).await
        }
    };
    let text = setup(start_agent(&url, &pane, None).await).await;
    let line = text
        .lines()
        .find_map(|l| l.strip_prefix("artifacts: "))
        .unwrap_or_else(|| panic!("{text:?}"));
    assert!(line.contains("- alpha (project)"), "{line}");
    assert!(line.contains("- bravo (project)"), "{line}");

    // Thirty artifacts: the section lists twenty and the count.
    for i in 0..28 {
        artifact_reply(&mut ws, lived(&format!("extra{i:02}"), None, None))
            .await
            .unwrap();
    }
    let (_, other) = space(&url, &dir.to_string_lossy()).await;
    let text = setup(start_agent(&url, &other, None).await).await;
    let line = text
        .lines()
        .find_map(|l| l.strip_prefix("artifacts: "))
        .unwrap_or_else(|| panic!("{text:?}"));
    assert_eq!(line.matches("(project)").count(), 20, "{line}");
    assert!(line.contains("30 artifacts in all"), "{line}");
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_put_to_an_agent_pane_is_stored_for_its_agent_and_goes_with_the_pane() {
    let (url, addr) = start_daemon_at().await;
    let (pane, _agent) = agent_pane(&url, None).await;
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");

    // Stored under the pane's own directory, named after what was sent, the path in the answer.
    let (status, body) = common::http(addr, "PUT", &format!("/uploads/{pane}/My%20Photo.jpg"), &bearer, b"jpeg bytes").await;
    assert_eq!(status, 201, "{body}");
    let first: serde_json::Value = serde_json::from_str(&body).unwrap();
    let path = std::path::PathBuf::from(first["path"].as_str().unwrap());
    assert!(path.ends_with(format!("uploads/{pane}/1-My_Photo.jpg")), "{path:?}");
    assert_eq!(first["bytes"], 10);
    assert_eq!(std::fs::read(&path).unwrap(), b"jpeg bytes");

    // The same name again takes the next number and leaves the first alone.
    let (status, body) = common::http(addr, "PUT", &format!("/uploads/{pane}/My%20Photo.jpg"), &bearer, b"other").await;
    assert_eq!(status, 201, "{body}");
    let second: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(second["name"], "2-My_Photo.jpg");
    assert_eq!(std::fs::read(&path).unwrap(), b"jpeg bytes");

    // Two at once never share a name.
    let same = format!("/uploads/{pane}/same.txt");
    let (a, b) = tokio::join!(
        common::http(addr, "PUT", &same, &bearer, b"a"),
        common::http(addr, "PUT", &same, &bearer, b"b"),
    );
    assert_eq!((a.0, b.0), (201, 201), "{a:?} {b:?}");
    let (a, b): (serde_json::Value, serde_json::Value) =
        (serde_json::from_str(&a.1).unwrap(), serde_json::from_str(&b.1).unwrap());
    assert_ne!(a["name"], b["name"]);

    // No token, a wrong one, or a browser's Origin is refused; so is a pane that is not an agent's.
    assert_eq!(common::http(addr, "PUT", &format!("/uploads/{pane}/x"), "", b"x").await.0, 401);
    assert_eq!(common::http(addr, "PUT", &format!("/uploads/{pane}/x"), "Authorization: Bearer nope\r\n", b"x").await.0, 401);
    let origin = format!("{bearer}Origin: http://{addr}\r\n");
    assert_eq!(common::http(addr, "PUT", &format!("/uploads/{pane}/x"), &origin, b"x").await.0, 403);
    assert_eq!(common::http(addr, "PUT", "/uploads/p999/x", &bearer, b"x").await.0, 404);
    assert_eq!(common::http(addr, "PUT", "/uploads/..%2Fetc/x", &bearer, b"x").await.0, 400);

    // A body declared over the limit is refused before a byte is read.
    let head = &bearer;
    let big = {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let request = format!(
            "PUT /uploads/{pane}/big.bin HTTP/1.1\r\nHost: {addr}\r\n{head}Content-Length: {}\r\nConnection: close\r\n\r\n",
            wheel_proto::UPLOAD_MAX_BYTES + 1
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        let _ = stream.read_to_string(&mut response).await;
        response
    };
    assert!(big.starts_with("HTTP/1.1 413"), "{big}");
    assert!(!path.parent().unwrap().join("1-big.bin").exists());

    // This machine's `uploads.file_limit` is the limit from the next upload on, and status says so.
    let mut ws = connect(&url).await;
    send(&mut ws, ClientMsg::SettingSet { req: Some(9801), key: "uploads.file_limit".into(), value: "25".into(), space: None, machine: true }).await;
    while !matches!(recv(&mut ws).await, ServerMsg::Settings { req: Some(9801), .. }) {}
    send(&mut ws, ClientMsg::Status { req: Some(9802) }).await;
    loop {
        if let ServerMsg::Status { req: Some(9802), host, .. } = recv(&mut ws).await {
            assert_eq!(host.upload_limit_mb, 25);
            break;
        }
    }
    let over = {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let request = format!(
            "PUT /uploads/{pane}/big.bin HTTP/1.1\r\nHost: {addr}\r\n{head}Content-Length: {}\r\nConnection: close\r\n\r\n",
            (25 << 20) + 1
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        let _ = stream.read_to_string(&mut response).await;
        response
    };
    assert!(over.starts_with("HTTP/1.1 413") && over.ends_with("over 25 MB"), "{over}");

    // DELETE takes one back; a name that leaves the directory is refused.
    let (status, _) = common::http(addr, "DELETE", &format!("/uploads/{pane}/2-My_Photo.jpg"), &bearer, b"").await;
    assert_eq!(status, 204);
    assert!(!path.parent().unwrap().join("2-My_Photo.jpg").exists());
    assert_eq!(common::http(addr, "DELETE", &format!("/uploads/{pane}/2-My_Photo.jpg"), &bearer, b"").await.0, 404);
    assert_eq!(common::http(addr, "DELETE", &format!("/uploads/{pane}/..%2F..%2Ftoken"), &bearer, b"").await.0, 400);

    // A pane's uploads hold at most 1 GiB together: past it an upload is refused and saying so,
    // and nothing already there is removed. A sparse file stands in for the rest of the gigabyte.
    let held: u64 = std::fs::read_dir(path.parent().unwrap()).unwrap().flatten().map(|e| e.metadata().unwrap().len()).sum();
    let filler = path.parent().unwrap().join("9-filler.bin");
    std::fs::File::create(&filler).unwrap().set_len((1 << 30) - held - 4).unwrap();
    let (status, body) = common::http(addr, "PUT", &format!("/uploads/{pane}/five.txt"), &bearer, b"12345").await;
    assert_eq!(status, 413, "{body}");
    assert!(body.contains(&format!("{pane}'s uploads hold 1023 MB of the 1024 MB a pane keeps")), "{body}");
    assert!(path.exists() && filler.exists());
    let (status, body) = common::http(addr, "PUT", &format!("/uploads/{pane}/four.txt"), &bearer, b"1234").await;
    assert_eq!(status, 201, "{body}");
    assert_eq!(common::http(addr, "DELETE", &format!("/uploads/{pane}/1-four.txt"), &bearer, b"").await.0, 204);

    // A chunked body, with no length to refuse up front, is cut off once it passes the room left.
    let (head, end) = (format!("{bearer}Transfer-Encoding: chunked\r\n"), "Connection: close\r\n\r\n");
    let chunked = |name: &str| format!("PUT /uploads/{pane}/{name} HTTP/1.1\r\nHost: {addr}\r\n{head}{end}");
    let send = |request: String, chunks: Vec<&'static [u8]>, go: tokio::sync::oneshot::Receiver<()>| async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        go.await.unwrap();
        for chunk in chunks {
            let _ = stream.write_all(format!("{:x}\r\n", chunk.len()).as_bytes()).await;
            let _ = stream.write_all(chunk).await;
            let _ = stream.write_all(b"\r\n").await;
        }
        let _ = stream.write_all(b"0\r\n\r\n").await;
        let mut response = String::new();
        let _ = stream.read_to_string(&mut response).await;
        response
    };
    let (now, go) = tokio::sync::oneshot::channel();
    now.send(()).unwrap();
    let cut = send(chunked("five.txt"), vec![b"123", b"45"], go).await;
    assert!(cut.starts_with("HTTP/1.1 413") && cut.contains("uploads hold 1023 MB"), "{cut}");

    // An upload measured before another to the same pane finished is checked again as it is placed.
    // The slow one sends its body once the fast one has its answer.
    let (placed, go) = tokio::sync::oneshot::channel();
    let slow = tokio::spawn(send(chunked("slow.txt"), vec![b"xy"], go));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (status, body) = common::http(addr, "PUT", &format!("/uploads/{pane}/fast.txt"), &bearer, b"abcd").await;
    assert_eq!(status, 201, "{body}");
    placed.send(()).unwrap();
    let slow = slow.await.unwrap();
    assert!(slow.starts_with("HTTP/1.1 413") && slow.contains("uploads hold 1024 MB"), "{slow}");
    assert!(!path.parent().unwrap().join("1-slow.txt").exists());

    // Closing the pane removes everything uploaded to it.
    let dir = path.parent().unwrap().to_path_buf();
    let mut ws = connect(&url).await;
    client_op(&mut ws, 72, ClientMsg::PaneClose { req: Some(72), pane: pane.clone(), force: false }).await;
    for _ in common::until_hung() {
        if !dir.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!dir.exists(), "{dir:?} is still there");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_may_read_the_upload_directory_which_exists_when_it_starts() {
    // The agent command records the arguments wheeld gives it, then runs the fake agent.
    let scratch = std::env::temp_dir().join(format!("wheel-upload-dir-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let (script, args) = (scratch.join("agent.sh"), scratch.join("args"));
    // It also writes whether the directory after --add-dir existed as it started.
    let existed = scratch.join("existed");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nprev=\nfor a in \"$@\"; do if [ \"$prev\" = --add-dir ]; then if [ -d \"$a\" ]; then echo yes; else echo no; fi > '{}'; fi; prev=$a; done\nexec '{}' \"$@\"\n",
            args.display(),
            existed.display(),
            env!("CARGO_BIN_EXE_wheel-fake-agent")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let (url, addr, _daemon) = start_daemon_with(script.to_str().unwrap(), None).await;
    let (pane, _agent) = agent_pane(&url, None).await;
    assert_eq!(std::fs::read_to_string(&existed).unwrap_or_default().trim(), "yes", "--add-dir named a directory missing at start");
    // An upload once the agent runs lands inside the directory it was given.
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let (status, body) = common::http(addr, "PUT", &format!("/uploads/{pane}/a.txt"), &bearer, b"a").await;
    assert_eq!(status, 201, "{body}");
    let stored: serde_json::Value = serde_json::from_str(&body).unwrap();
    let given = std::fs::read_to_string(&args).unwrap();
    let given: Vec<&str> = given.lines().collect();
    let at = given.iter().position(|a| *a == "--add-dir").unwrap_or_else(|| panic!("no --add-dir in {given:?}"));
    let dir = std::path::Path::new(given[at + 1]);
    assert!(dir.ends_with("uploads") && dir.is_dir(), "{dir:?}");
    assert!(std::path::Path::new(stored["path"].as_str().unwrap()).starts_with(dir), "{stored} is outside {dir:?}");
    common::remove(&scratch);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_the_agent_starts_itself_holds_it_busy_until_it_ends() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach_and_send(&mut ws, &agent, "then wake").await;
    // The prompt's turn ends, then the agent starts another that waits on a permission answer.
    let perm = next_perm(&mut ws).await;
    let held = layout(&url).await;
    assert_eq!(held["spaces"][0]["root"]["state"]["phase"], "busy", "{held}");
    send(
        &mut ws,
        ClientMsg::PermAnswer {
            req: None,
            id: perm.id,
            choice: "allow".into(),
        },
    )
    .await;
    // Its result ends it: the agent is ready again.
    loop {
        let now = layout(&url).await;
        if now["spaces"][0]["root"]["state"]["phase"] == "ready" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_stops_a_turn_the_agent_started_itself() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = ready_agent(&url).await;
    attach_and_send(&mut ws, &agent, "then wake").await;
    let _perm = next_perm(&mut ws).await;
    send(&mut ws, ClientMsg::AgentCancel { req: Some(77), agent: agent.clone() }).await;
    loop {
        let now = layout(&url).await;
        if now["spaces"][0]["root"]["state"]["phase"] == "ready" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// The first `lease` event for `key` that `ws` hears, skipping other keys and other messages.
async fn next_lease(ws: &mut Ws, key: &str) -> Option<String> {
    loop {
        if let ServerMsg::Lease { key: k, owner } = recv(ws).await {
            if k == key {
                return owner;
            }
        }
    }
}

/// The voice lease, as the phone and the Mac use it: one holder; the other client claiming takes it and
/// the first hears that it lost it, within a second; leases on other keys are untouched; a non-holder
/// cannot release; closing the holder's connection frees it; `status` lists both ops.
#[tokio::test(flavor = "multi_thread")]
async fn one_client_holds_voice_and_a_claim_elsewhere_takes_it() {
    let url = start_daemon().await;
    let mut phone = connect(&url).await;
    let mut mac = connect(&url).await;

    send(&mut phone, ClientMsg::Status { req: Some(100) }).await;
    let ops = loop {
        if let ServerMsg::Status { req: Some(100), ops, .. } = recv(&mut phone).await {
            break ops;
        }
    };
    assert!(ops.iter().any(|o| o == "lease_claim") && ops.iter().any(|o| o == "lease_release"), "{ops:?}");

    send(&mut phone, ClientMsg::LeaseClaim { req: Some(101), key: "voice".into(), token: None }).await;
    let phone_id = loop {
        if let ServerMsg::LeaseClaimed { req: 101, key, owner } = recv(&mut phone).await {
            assert_eq!(key, "voice");
            break owner;
        }
    };
    assert_eq!(next_lease(&mut mac, "voice").await, Some(phone_id.clone()));

    send(&mut mac, ClientMsg::LeaseClaim { req: Some(102), key: "other".into(), token: None }).await;
    send(&mut mac, ClientMsg::LeaseClaim { req: Some(103), key: "voice".into(), token: Some("mac-call".into()) }).await;
    let mac_id = loop {
        if let ServerMsg::LeaseClaimed { req: 103, owner, .. } = recv(&mut mac).await {
            break owner;
        }
    };
    assert_ne!(phone_id, mac_id);
    // The phone hears the Mac took voice without asking.
    let lost = loop {
        let owner = next_lease(&mut phone, "voice").await;
        if owner != Some(phone_id.clone()) {
            break owner;
        }
    };
    assert_eq!(lost, Some(mac_id.clone()));

    // A client that missed that event reads the holder from `status`.
    send(&mut phone, ClientMsg::Status { req: Some(107) }).await;
    let leases = loop {
        if let ServerMsg::Status { req: Some(107), leases, .. } = recv(&mut phone).await {
            break leases;
        }
    };
    assert_eq!(leases.get("voice"), Some(&mac_id), "{leases:?}");

    send(&mut phone, ClientMsg::LeaseClaim { req: Some(108), key: "Voice Mode!".into(), token: None }).await;
    loop {
        if let ServerMsg::Error { req: Some(108), message, .. } = recv(&mut phone).await {
            assert!(message.contains("lease key"), "{message:?}");
            break;
        }
    }

    send(&mut phone, ClientMsg::LeaseRelease { req: Some(104), key: "voice".into() }).await;
    loop {
        if let ServerMsg::Error { req: Some(104), message, .. } = recv(&mut phone).await {
            assert!(message.contains("does not hold voice"), "{message:?}");
            break;
        }
    }

    drop(mac);
    let mut freed = std::collections::HashMap::new();
    while freed.len() < 2 {
        if let ServerMsg::Lease { key, owner } = recv(&mut phone).await {
            if owner.is_none() {
                freed.insert(key, ());
            }
        }
    }
    assert!(freed.contains_key("voice") && freed.contains_key("other"), "closing frees every key it held");

    send(&mut phone, ClientMsg::LeaseClaim { req: Some(105), key: "voice".into(), token: None }).await;
    send(&mut phone, ClientMsg::LeaseRelease { req: Some(106), key: "voice".into() }).await;
    loop {
        if let ServerMsg::Ok { req: 106 } = recv(&mut phone).await {
            break;
        }
    }

    // A dropped client takes the lease back only while nobody else has it.
    let mut back = connect(&url).await;
    send(&mut back, ClientMsg::LeaseReclaim { req: Some(109), key: "voice".into(), token: "mac-call".into() }).await;
    loop {
        if let ServerMsg::LeaseClaimed { req: 109, .. } = recv(&mut back).await {
            break;
        }
    }
    let mut late = connect(&url).await;
    send(&mut late, ClientMsg::LeaseReclaim { req: Some(110), key: "voice".into(), token: "other-call".into() }).await;
    loop {
        if let ServerMsg::Error { req: Some(110), message, .. } = recv(&mut late).await {
            assert!(message.contains("another connection holds"), "{message:?}");
            break;
        }
    }
    // The old connection, not yet seen to have closed, does not keep it from its own client.
    send(&mut late, ClientMsg::LeaseReclaim { req: Some(111), key: "voice".into(), token: "mac-call".into() }).await;
    loop {
        if let ServerMsg::LeaseClaimed { req: 111, .. } = recv(&mut late).await {
            break;
        }
    }
}

/// What an op answered: Ok, or the error's message.
async fn op_result(ws: &mut Ws, req: u64, msg: ClientMsg) -> Result<(), String> {
    send(ws, msg).await;
    loop {
        match recv(ws).await {
            ServerMsg::Ok { req: r } if r == req => return Ok(()),
            ServerMsg::Error { req: Some(r), message, .. } if r == req => return Err(message),
            _ => {}
        }
    }
}

/// The agent `status` names as voice mode's, and the voice agent speaking for it.
async fn status_voice(ws: &mut Ws, req: u64) -> (Option<String>, Option<wheel_proto::VoiceAgentInfo>) {
    send(ws, ClientMsg::Status { req: Some(req) }).await;
    loop {
        if let ServerMsg::Status { req: Some(r), voice, voice_agent, .. } = recv(ws).await {
            if r == req {
                return (voice, voice_agent);
            }
        }
    }
}

/// Whether process `pid` runs: listed by `ps` and not a zombie.
fn alive(pid: u32) -> bool {
    let out = std::process::Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().unwrap();
    let stat = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    !stat.is_empty() && !stat.starts_with('Z')
}

/// Wait up to two seconds for process `pid` to end.
async fn ended(pid: u32) -> bool {
    for _ in common::until_hung() {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    false
}

/// The voice agent's pid once `status` names one.
async fn voice_pid(ws: &mut Ws, req: u64) -> u32 {
    let (_, info) = status_voice(ws, req).await;
    info.expect("a voice agent runs").pid
}

/// Queue `text` for `agent` and return its turn.
async fn queue_turn(ws: &mut Ws, req: u64, agent: &str, text: &str) -> u64 {
    send(ws, ClientMsg::AgentSend { req: Some(req), agent: agent.into(), text: text.into() }).await;
    loop {
        if let ServerMsg::AgentQueued { req: r, turn, .. } = recv(ws).await {
            if r == req {
                return turn;
            }
        }
    }
}

/// Everything the voice agent says for `turn` up to its next `done`, the `ms` of its last chunk,
/// and every turn it spoke for before.
async fn voice_said(ws: &mut Ws, turn: u64) -> (String, u64, Vec<u64>, bool) {
    let (mut text, mut before) = (String::new(), Vec::new());
    loop {
        if let ServerMsg::VoiceSaid { turn: t, text: chunk, ms, done, reply, .. } = recv(ws).await {
            if t != turn {
                before.push(t);
            } else if done {
                return (text, ms, before, reply);
            } else {
                text.push_str(&chunk);
            }
        }
    }
}

/// A message the fake agent stays silent on until the returned file exists.
fn hold_until() -> (String, std::path::PathBuf) {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let release = std::env::temp_dir().join(format!("wheel-release-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    let _ = std::fs::remove_file(&release);
    (format!("hold until {}", release.display()), release)
}

/// Each client's call holds a lease of its own: two connections keep a call each, on two agents or
/// one, and a connection moving its call to a new lease keeps it when it gives the old one up.
#[tokio::test(flavor = "multi_thread")]
async fn each_client_keeps_its_own_voice_call() {
    let url = start_daemon().await;
    let (_, pane) = space(&url, "/tmp").await;
    let agent = start_agent(&url, &pane, None).await;
    let mut phone = connect(&url).await;
    let mut mac = connect(&url).await;
    let mut watch = connect(&url).await;
    attach(&mut watch, &agent, 50).await;
    let claim = |req, key: &str| ClientMsg::LeaseClaim { req: Some(req), key: key.into(), token: None };
    let release = |req, key: &str| ClientMsg::LeaseRelease { req: Some(req), key: key.into() };
    let voice = |req, agent: &str| ClientMsg::AgentVoice { req: Some(req), agent: Some(agent.into()) };

    send(&mut phone, claim(1, "voice.phone")).await;
    while !matches!(recv(&mut phone).await, ServerMsg::LeaseClaimed { req: 1, .. }) {}
    op_result(&mut phone, 2, voice(2, &agent)).await.unwrap();
    let phones = voice_pid(&mut watch, 3).await;

    send(&mut mac, claim(4, "voice.mac")).await;
    while !matches!(recv(&mut mac).await, ServerMsg::LeaseClaimed { req: 4, .. }) {}
    op_result(&mut mac, 5, voice(5, &agent)).await.unwrap();
    let macs = voice_pid(&mut watch, 6).await;
    assert_ne!(phones, macs, "each call has a voice agent");
    assert!(alive(phones), "the Mac's call does not end the phone's");

    // The Mac moves its call to a new lease on the same connection, names it, then gives the old one up.
    send(&mut mac, claim(7, "voice.mac-2")).await;
    while !matches!(recv(&mut mac).await, ServerMsg::LeaseClaimed { req: 7, .. }) {}
    op_result(&mut mac, 70, voice(70, &agent)).await.unwrap();
    let macs = voice_pid(&mut watch, 71).await;
    op_result(&mut mac, 8, release(8, "voice.mac")).await.unwrap();
    assert!(alive(macs), "giving the old lease up leaves the moved call");

    // Another move whose new call is never named: the old lease takes its call with it.
    send(&mut mac, claim(72, "voice.mac-3")).await;
    while !matches!(recv(&mut mac).await, ServerMsg::LeaseClaimed { req: 72, .. }) {}
    op_result(&mut mac, 9, release(9, "voice.mac-2")).await.unwrap();
    assert!(ended(macs).await, "a released lease ends the call named under it");
    assert!(alive(phones), "the phone's call goes on");
    let (named, _) = status_voice(&mut watch, 10).await;
    assert_eq!(named, Some(agent.clone()));
    let text = reply(&mut watch, &agent, "show voice").await;
    assert!(text.starts_with("voice: Voice mode is on"), "the line stays while a call talks to the agent: {text:?}");

    drop(phone);
    assert!(ended(phones).await);
}

/// The voice agent runs on the model set for its program (wheel-oq8b.8), which `settings_ls`
/// offers beside the default.
#[tokio::test(flavor = "multi_thread")]
async fn the_voice_agent_runs_on_the_model_set_for_its_program() {
    let url = start_daemon().await;
    let (_, pane) = space(&url, "/tmp").await;
    let agent = start_agent(&url, &pane, None).await;
    let mut phone = connect(&url).await;
    let mut chat = connect(&url).await;
    let set = ClientMsg::SettingSet { req: Some(301), key: "agent.claude.voice_model".into(), value: "sonnet".into(), space: None, machine: true };
    send(&mut chat, set).await;
    let key = loop {
        if let ServerMsg::Settings { req: Some(301), settings, .. } = recv(&mut chat).await {
            break settings.into_iter().find(|s| s.key == "agent.claude.voice_model").expect("listed");
        }
    };
    assert_eq!((key.value.as_str(), key.default.as_str()), ("sonnet", "haiku"));
    assert_eq!(key.choices.first().map(String::as_str), Some("haiku"));
    assert!(key.choices.iter().any(|c| c == "sonnet"), "{:?}", key.choices);
    assert_eq!(key.choices.len(), key.choice_names.len());

    send(&mut phone, ClientMsg::LeaseClaim { req: Some(302), key: "voice".into(), token: None }).await;
    while !matches!(recv(&mut phone).await, ServerMsg::LeaseClaimed { req: 302, .. }) {}
    op_result(&mut phone, 303, ClientMsg::AgentVoice { req: Some(303), agent: Some(agent.clone()) }).await.unwrap();
    let (_, info) = status_voice(&mut chat, 304).await;
    assert_eq!(info.expect("a voice agent").model, "sonnet");

    // With no agent left, the choices are still the ones its program last listed.
    client_op(&mut chat, 305, ClientMsg::PaneClose { req: Some(305), pane, force: true }).await;
    send(&mut chat, ClientMsg::SettingUnset { req: Some(306), key: "agent.claude.voice_model".into(), space: None, machine: true }).await;
    let key = loop {
        if let ServerMsg::Settings { req: Some(306), settings, .. } = recv(&mut chat).await {
            break settings.into_iter().find(|s| s.key == "agent.claude.voice_model").expect("listed");
        }
    };
    assert!(key.choices.iter().any(|c| c == "sonnet"), "{:?}", key.choices);
}

/// `agent_voice` (ADR-0055, ADR-0059): refused without the `voice` lease and for pi;
/// with it, a named Claude agent gets a Haiku voice agent with no tools whose speech streams to the
/// holder before the voiced agent's turn ends and never enters its transcript, while each turn of
/// the voiced agent carries the card-only voice line. Another client taking the lease, the holder's
/// connection closing, naming none and the agent ending each end the voice agent's process.
#[tokio::test(flavor = "multi_thread")]
async fn a_voiced_claude_agent_gets_a_haiku_voice_agent_that_speaks_for_it() {
    let url = start_daemon().await;
    let (_, pane) = space(&url, "/tmp").await;
    let agent = start_agent(&url, &pane, None).await;
    let pi = pi_agent(&url).await;
    let mut phone = connect(&url).await;
    let mut mac = connect(&url).await;
    let mut chat = connect(&url).await;
    attach(&mut chat, &agent, 50).await;
    let voice = |req, agent: Option<&str>| ClientMsg::AgentVoice { req: Some(req), agent: agent.map(String::from) };

    let refused = op_result(&mut phone, 201, voice(201, Some(&agent))).await;
    assert!(refused.as_ref().is_err_and(|m| m.contains("does not hold the voice lease")), "{refused:?}");
    assert_eq!(reply(&mut chat, &agent, "show voice").await.lines().next(), Some("voice: -"));

    send(&mut phone, ClientMsg::LeaseClaim { req: Some(202), key: "voice".into(), token: None }).await;
    while !matches!(recv(&mut phone).await, ServerMsg::LeaseClaimed { req: 202, .. }) {}
    let refused = op_result(&mut phone, 204, voice(204, Some(&pi))).await;
    assert_eq!(refused, Err("pi has no voice mode".into()));
    assert_eq!(status_voice(&mut chat, 205).await, (None, None), "a refusal starts no voice agent");

    // Case 2 and 6: a pane id names its agent, whose voice agent runs claude on haiku with no tools.
    op_result(&mut phone, 206, voice(206, Some(&pane))).await.unwrap();
    let (named, info) = status_voice(&mut chat, 207).await;
    assert_eq!(named, Some(agent.clone()));
    let info = info.expect("status names the voice agent");
    assert_eq!((info.harness.as_str(), info.model.as_str()), ("claude", "haiku"));
    assert!(alive(info.pid), "the voice agent's process runs");
    let ps = std::process::Command::new("ps").args(["-o", "args=", "-p", &info.pid.to_string()]).output().unwrap();
    let args = String::from_utf8_lossy(&ps.stdout).to_string();
    for flag in ["--model haiku", "--tools", "--system-prompt", "--no-session-persistence", "--strict-mcp-config"] {
        assert!(args.contains(flag), "{flag} in {args}");
    }
    assert!(!args.contains("--allowedTools"), "{args}");
    let text = reply(&mut chat, &agent, "show voice").await;
    assert!(text.starts_with("voice: Voice mode is on: the"), "{text:?}");

    // Case 1: the voice agent acknowledges the message while the voiced agent is still silent,
    // then speaks the gist of its reply once the turn ends.
    let (held, release) = hold_until();
    let turn = queue_turn(&mut chat, 208, &agent, &held).await;
    let (ack, _, _, is_reply) = voice_said(&mut phone, turn).await;
    assert!(!is_reply, "an acknowledgement is not the reply");
    let acked_at = wheel_proto::unix_ms_now();
    assert_eq!(ack, format!("Voice says: {held}."));
    std::fs::write(&release, "").unwrap();
    let (gist, _, _, is_reply) = voice_said(&mut phone, turn).await;
    assert!(is_reply, "the line about the finished reply says so");
    assert_eq!(gist, format!("Voice says: echo: {held}."));

    // Case 3: the voiced agent's transcript holds its full reply and nothing the voice agent said.
    let mut fresh = connect(&url).await;
    let events = attach_stamped(&mut fresh, &agent, 209).await;
    let ended_at = events
        .iter()
        .find_map(|e| matches!(e.event, AgentEvent::TurnEnd { turn: t, .. } if t == turn).then_some(e.at).flatten())
        .expect("the turn ended");
    assert!(acked_at < ended_at, "voice spoke at {acked_at}, the turn ended at {ended_at}");
    let transcript: String = events.iter().filter_map(|e| match &e.event { AgentEvent::Text { text } => Some(text.as_str()), _ => None }).collect();
    assert!(transcript.contains(&format!("echo: {held}")), "{transcript}");
    assert!(!transcript.contains("Voice says"), "{transcript}");

    // A new message interrupts what the voice agent is still saying about the last one.
    let slow = queue_turn(&mut chat, 210, &agent, "slow voice one").await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let next = queue_turn(&mut chat, 211, &agent, "second message").await;
    let (said, _, before, _) = voice_said(&mut phone, next).await;
    assert_eq!(said, "Voice says: second message.");
    assert!(!before.contains(&slow), "nothing was said for the interrupted message: {before:?}");

    // Nothing is said partway through a turn: after the acknowledgement, the gist of the reply is
    // the next thing said, though the turn wrote text and ran a tool call first.
    let narrated = queue_turn(&mut chat, 300, &agent, "narrate").await;
    let (ack, _, _, _) = voice_said(&mut phone, narrated).await;
    assert_eq!(ack, "Voice says: narrate.");
    let (gist, gist_ms, _, _) = voice_said(&mut phone, narrated).await;
    // The fake voice agent says the reply's first line: text from before the tool call is kept.
    assert_eq!(gist, "Voice says: Looking at the parser.");
    assert!(gist_ms >= 3000, "the gist comes after the reply, {gist_ms} ms after sending");

    // A new message mid-turn silences the rest of the old turn: its reply at 3 s is not spoken; the
    // new message is.
    let old = queue_turn(&mut chat, 302, &agent, "narrate twice").await;
    voice_said(&mut phone, old).await;
    let next = queue_turn(&mut chat, 303, &agent, "plain message").await;
    let (ack, _, before, _) = voice_said(&mut phone, next).await;
    assert_eq!(ack, "Voice says: plain message.");
    let (gist, _, after, _) = voice_said(&mut phone, next).await;
    assert_eq!(gist, "Voice says: echo: plain message.");
    assert!(!before.contains(&old) && !after.contains(&old), "nothing more was said for the old turn: {before:?} {after:?}");

    // Case 4: the Mac takes voice over, which ends the phone's voice agent.
    let pid = voice_pid(&mut chat, 212).await;
    send(&mut mac, ClientMsg::LeaseClaim { req: Some(213), key: "voice".into(), token: None }).await;
    while !matches!(recv(&mut mac).await, ServerMsg::LeaseClaimed { req: 213, .. }) {}
    assert_eq!(status_voice(&mut chat, 214).await, (None, None));
    assert!(ended(pid).await, "a takeover ends the voice agent");
    assert_eq!(reply(&mut chat, &agent, "show voice").await.lines().next(), Some("voice: -"));
    let refused = op_result(&mut phone, 215, voice(215, Some(&agent))).await;
    assert!(refused.is_err(), "the phone no longer holds voice");

    // The Mac names it, then closes: the voice agent goes with its connection.
    op_result(&mut mac, 216, voice(216, Some(&agent))).await.unwrap();
    let pid = voice_pid(&mut chat, 217).await;
    // A voice agent that dies on its own is reported to the connection it spoke to.
    assert!(std::process::Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap().success());
    loop {
        if let ServerMsg::VoiceGone { agent: gone } = recv(&mut mac).await {
            assert_eq!(gone, agent);
            break;
        }
    }
    drop(mac);
    let mut cleared = (Some(String::new()), None);
    for (req, ()) in (218..).zip(common::until_hung()) {
        cleared = status_voice(&mut chat, req).await;
        if cleared.0.is_none() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(cleared, (None, None), "closing the holder's connection clears the voiced agent");
    assert!(ended(pid).await, "closing the connection ends the voice agent");

    // Naming none ends it.
    send(&mut phone, ClientMsg::LeaseClaim { req: Some(261), key: "voice".into(), token: None }).await;
    while !matches!(recv(&mut phone).await, ServerMsg::LeaseClaimed { req: 261, .. }) {}
    op_result(&mut phone, 262, voice(262, Some(&agent))).await.unwrap();
    let pid = voice_pid(&mut chat, 263).await;
    op_result(&mut phone, 264, voice(264, None)).await.unwrap();
    assert_eq!(status_voice(&mut chat, 265).await, (None, None));
    assert!(ended(pid).await, "naming none ends the voice agent");

    // The voiced agent ending ends it.
    op_result(&mut phone, 266, voice(266, Some(&agent))).await.unwrap();
    let pid = voice_pid(&mut chat, 267).await;
    client_op(&mut chat, 268, ClientMsg::PaneClose { req: Some(268), pane: pane.clone(), force: false }).await;
    assert!(ended(pid).await, "the agent ending ends the voice agent");
    assert_eq!(status_voice(&mut chat, 269).await, (None, None));
}

#[tokio::test]
async fn a_voiced_codex_agent_gets_a_terra_voice_agent_that_speaks_for_it() {
    let url = start_daemon().await;
    let agent = codex_agent(&url).await;
    let mut phone = connect(&url).await;
    let mut chat = connect(&url).await;
    attach(&mut chat, &agent, 50).await;
    let voice = |req, agent: Option<&str>| ClientMsg::AgentVoice { req: Some(req), agent: agent.map(String::from) };
    send(&mut phone, ClientMsg::LeaseClaim { req: Some(1), key: "voice".into(), token: None }).await;
    while !matches!(recv(&mut phone).await, ServerMsg::LeaseClaimed { req: 1, .. }) {}

    assert_eq!(reply(&mut chat, &agent, "show voice").await.lines().next(), Some("voice: - | echo: show voice"));

    // Case 2: status names a Codex voice agent on gpt-6.1-terra. The fake refuses its thread
    // unless it is ephemeral, read-only and never asks.
    op_result(&mut phone, 2, voice(2, Some(&agent))).await.unwrap();
    let (named, info) = status_voice(&mut chat, 3).await;
    assert_eq!(named, Some(agent.clone()));
    let info = info.expect("status names the voice agent");
    assert_eq!((info.harness.as_str(), info.model.as_str()), ("codex", "gpt-6.1-terra"));
    assert!(alive(info.pid), "the voice agent's process runs");

    // Case 1: the voice agent speaks the message while the voiced agent is silent, then the gist
    // of its reply, which is the whole prompt echoed: the voice line rides beside the message.
    let (held, release) = hold_until();
    let turn = queue_turn(&mut chat, 4, &agent, &held).await;
    let (ack, _, _, is_reply) = voice_said(&mut phone, turn).await;
    assert!(!is_reply, "an acknowledgement is not the reply");
    assert_eq!(ack, format!("Voice says: {held}."));
    std::fs::write(&release, "").unwrap();
    let (gist, _, _, _) = voice_said(&mut phone, turn).await;
    assert_eq!(gist, format!("Voice says: echo: {held}."));
    let told = reply(&mut chat, &agent, "show voice").await;
    assert!(told.contains("voice: Voice mode is on: the") && !told.contains("(heard)"), "{told:?}");
    let heard = |req| ClientMsg::AgentVoiceHeard { req: Some(req), agent: agent.clone(), heard: "One.".into() };
    let refused = op_result(&mut chat, 301, heard(301)).await;
    assert!(refused.as_ref().is_err_and(|m| m.contains("voice lease")), "{refused:?}");
    op_result(&mut phone, 302, heard(302)).await.unwrap();
    let told = reply(&mut chat, &agent, "show voice").await;
    assert!(told.contains("(heard)"), "{told:?}");
    let told = reply(&mut chat, &agent, "show voice").await;
    assert!(!told.contains("(heard)"), "told once: {told:?}");

    op_result(&mut phone, 5, voice(5, None)).await.unwrap();
    assert!(ended(info.pid).await, "naming none ends the voice agent");

    // Naming none while a voice agent is still starting wins over it, and the connection answers
    // other ops meanwhile.
    // Both go in one write: sent apart, the second can reach wheeld after the fake agent is ready.
    let naming = serde_json::to_string(&voice(9, Some(&agent))).unwrap();
    phone.stream.feed(Message::Text(naming.into())).await.unwrap();
    op_result(&mut phone, 10, voice(10, None)).await.unwrap();
    let mut replaced = None;
    while replaced.is_none() {
        if let ServerMsg::Error { req: Some(9), message, .. } = recv(&mut phone).await {
            replaced = Some(message);
        }
    }
    assert_eq!(replaced.as_deref(), Some("a later agent_voice replaced this one"));
    assert_eq!(status_voice(&mut chat, 11).await, (None, None));

    // Case 3: a Codex whose model list lacks Terra refuses voice mode, naming what it offers.
    let fake = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let (url, _, _daemon) = start_daemon_with(&format!("{fake} --no-terra"), None).await;
    let agent = codex_agent(&url).await;
    let mut phone = connect(&url).await;
    send(&mut phone, ClientMsg::LeaseClaim { req: Some(6), key: "voice".into(), token: None }).await;
    while !matches!(recv(&mut phone).await, ServerMsg::LeaseClaimed { req: 6, .. }) {}
    let refused = op_result(&mut phone, 7, voice(7, Some(&agent))).await;
    assert_eq!(
        refused,
        Err(r#"the agent does not know the model gpt-6.1-terra; it offers ["fake-codex", "fake-codex-mini"]"#.into())
    );
    assert_eq!(status_voice(&mut phone, 8).await, (None, None), "a refusal starts no voice agent");
}

/// A message steered into a turn that began before voice mode carries the voice line, and the
/// line is gone from the first message after voice mode names none (ADR-0055).
#[tokio::test]
async fn a_steered_codex_message_carries_the_voice_line_only_while_voiced() {
    let url = start_daemon().await;
    let agent = codex_agent(&url).await;
    let mut phone = connect(&url).await;
    let mut chat = connect(&url).await;
    attach(&mut chat, &agent, 1).await;
    queue(&mut chat, &agent, "work slowly 30", 2).await;
    until_turn_start(&mut chat, 1).await;
    send(&mut phone, ClientMsg::LeaseClaim { req: Some(3), key: "voice".into(), token: None }).await;
    while !matches!(recv(&mut phone).await, ServerMsg::LeaseClaimed { req: 3, .. }) {}
    op_result(&mut phone, 4, ClientMsg::AgentVoice { req: Some(4), agent: Some(agent.clone()) }).await.unwrap();
    queue(&mut chat, &agent, "show voice", 5).await;
    let now = ClientMsg::AgentSendNow { req: Some(7), agent: agent.clone(), turn: 2 };
    assert_eq!(ok_or_error(&mut chat, now, 7).await, ServerMsg::Ok { req: 7 });
    let said = said_in(&events_until_ended(&mut chat, &[1, 2]).await);
    assert!(said.contains("voice: Voice mode is on: the"), "{said:?}");

    op_result(&mut phone, 6, ClientMsg::AgentVoice { req: Some(6), agent: None }).await.unwrap();
    let told = reply(&mut chat, &agent, "show voice").await;
    assert!(told.contains("voice: -"), "{told:?}");
}

/// What `agent_card` answered: Ok, or the error's message.
async fn card_reply(ws: &mut Ws, req: u64, agent: &str, pane: Option<&str>, artifact: Option<&str>) -> Result<(), String> {
    send(ws, ClientMsg::AgentCard { req: Some(req), agent: agent.into(), pane: pane.map(String::from), artifact: artifact.map(String::from) }).await;
    loop {
        match recv(ws).await {
            ServerMsg::Ok { req: r } if r == req => return Ok(()),
            ServerMsg::Error { req: Some(r), message, .. } if r == req => return Err(message),
            _ => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_names_a_pane_or_an_artifact_and_lands_in_the_transcript() {
    let (url, addr, daemon) = start_daemon_with(env!("CARGO_BIN_EXE_wheel-fake-agent"), None).await;
    let dir = std::env::temp_dir().join(format!("wheel-card-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (space_id, pane) = space(&url, &dir.to_string_lossy()).await;
    let agent = start_agent(&url, &pane, None).await;
    let (_, other) = space(&url, "/tmp").await;
    let mut ws = connect(&url).await;
    artifact_reply(&mut ws, lived("board", None, None)).await.unwrap();

    card_reply(&mut ws, 801, &pane, Some(&other), None).await.unwrap();
    card_reply(&mut ws, 802, &agent, None, Some("board")).await.unwrap();
    let events = transcript_when(&mut ws, &agent, |events| events.iter().filter(|e| matches!(e, AgentEvent::Card { .. })).count() == 2).await;
    let cards: Vec<_> = events.into_iter().filter_map(|e| match e { AgentEvent::Card { card } => Some(card), _ => None }).collect();
    assert_eq!(cards[0], wheel_proto::CardRef::Pane { pane: other.clone() });
    let wheel_proto::CardRef::Artifact { id, name, scope, space } = &cards[1] else { panic!("{cards:?}") };
    assert_eq!((name.as_str(), *scope, space.as_deref()), ("board", wheel_proto::ArtifactScope::Project, Some(space_id.as_str())));
    // The card's page is served under its own id, as a web pane's is.
    std::fs::write(dir.join(".wheel/artifacts/board/index.html"), "<p>card page</p>").unwrap();
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let (status, body) = common::http(addr, "GET", &format!("/artifacts/{id}/"), &bearer, b"").await;
    assert_eq!((status, body.as_str()), (200, "<p>card page</p>"));
    let (status, _) = common::http(addr, "GET", &format!("/artifacts/{id}/.wheel/wheel.css"), &bearer, b"").await;
    assert_eq!(status, 200);
    let (status, _) = common::http(addr, "GET", "/artifacts/k999999/", &bearer, b"").await;
    assert_eq!(status, 404);
    // The card's page is watched as a web pane's is: a change to its files reloads it.
    std::fs::write(dir.join(".wheel/artifacts/board/index.html"), "<p>changed</p>").unwrap();
    let reloaded = tokio::time::timeout(common::HANG, async {
        loop {
            if let ServerMsg::PaneReload { pane, .. } = recv(&mut ws).await {
                if pane == *id {
                    break;
                }
            }
        }
    })
    .await;
    assert!(reloaded.is_ok(), "no pane_reload for card page {id}");
    // An agent keeps the pages of its newest 8 artifact cards; the oldest ends.
    for n in 0..8 {
        card_reply(&mut ws, 810 + n, &agent, None, Some("board")).await.unwrap();
    }
    let (status, _) = common::http(addr, "GET", &format!("/artifacts/{id}/"), &bearer, b"").await;
    assert_eq!(status, 404, "the ninth card ends the first card's page");

    assert_eq!(card_reply(&mut ws, 803, &agent, Some("p999999"), None).await, Err("no pane p999999".into()));
    let missing = card_reply(&mut ws, 804, &agent, None, Some("nowhere")).await.unwrap_err();
    assert!(missing.starts_with("no artifact nowhere"), "{missing}");
    let both = card_reply(&mut ws, 805, &agent, Some(&other), Some("board")).await.unwrap_err();
    assert_eq!(both, "a card names exactly one of a pane and an artifact");
    assert!(card_reply(&mut ws, 806, &agent, None, None).await.is_err());
    daemon.abort();
    common::remove(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_keeps_the_complete_resolved_sandbox_and_inherits_the_reviewer() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = codex_agent(&url).await;
    attach(&mut ws, &agent, 1).await;
    let text = reply(&mut ws, &agent, "show setup").await;
    assert!(text.contains("\"networkAccess\":true"), "{text}");
    assert!(text.contains("/tmp/wheel-extra-root"), "{text}");
    assert!(text.contains("\"excludeSlashTmp\":true"), "{text}");
    let options = config_of(&mut ws, &agent, 2).await;
    assert_eq!(current(&options, "reviewer"), "auto_review");
}

/// Set through the public socket and wait for the driver's acknowledgement.
async fn codex_config_ok(ws: &mut Ws, agent: &str, req: u64, config: &str, value: &str) {
    let answer = client_op(ws, req, ClientMsg::AgentConfigSet {
        req: Some(req), agent: agent.into(), config: config.into(), value: value.into(),
    }).await;
    assert!(matches!(answer, ServerMsg::Ok { .. }), "{answer:?}");
}

fn setup_permissions(text: &str) -> serde_json::Value {
    let json = text.split(" | ").find_map(|line| line.strip_prefix("permissions: ")).expect(text);
    serde_json::from_str(json).unwrap()
}

/// Simulate a settings update written by a native Codex process while Wheel is not its owner.
fn edit_codex_permissions(home: &std::path::Path, thread: &str, edit: impl FnOnce(&mut serde_json::Value)) -> serde_json::Value {
    use std::io::Write as _;
    let rollout = std::fs::read_dir(home.join("sessions/2026/01/01")).unwrap().flatten()
        .map(|e| e.path()).find(|p| p.to_string_lossy().ends_with(&format!("-{thread}.jsonl"))).unwrap();
    let text = std::fs::read_to_string(&rollout).unwrap();
    let mut settings = text.lines().rev().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find_map(|e| (e["payload"]["type"] == "permissions").then(|| e["payload"]["settings"].clone())).unwrap();
    edit(&mut settings);
    let entry = serde_json::json!({"type": "event_msg", "payload": {"type": "permissions", "settings": settings}});
    writeln!(std::fs::OpenOptions::new().append(true).open(rollout).unwrap(), "{entry}").unwrap();
    settings
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_reviewer_and_policy_are_independent_and_sandbox_changes_are_resolved() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let agent = codex_agent(&url).await;
    attach(&mut ws, &agent, 1).await;
    config_set_refused(&mut ws, &agent, 2, "reviewer", "guardian_subagent", "does not take").await;
    config_set_refused(&mut ws, &agent, 3, "mode", "untrusted", "does not take").await;
    codex_config_ok(&mut ws, &agent, 4, "reviewer", "user").await;
    let options = config_of(&mut ws, &agent, 5).await;
    assert_eq!(current(&options, "reviewer"), "user");
    assert_eq!(current(&options, "mode"), "on-request");
    codex_config_ok(&mut ws, &agent, 6, "mode", "never").await;
    let permissions = setup_permissions(&reply(&mut ws, &agent, "show setup").await);
    assert_eq!(permissions["approvalsReviewer"], "user");
    assert_eq!(permissions["approvalPolicy"], "never");
    let thread = layout(&url).await["spaces"][0]["root"]["conversation"].as_str().unwrap().to_string();
    codex_config_ok(&mut ws, &agent, 7, "sandbox", "read-only").await;
    // The sandbox selection is durable even when the person switches chats before another turn.
    switch_of(&mut ws, &agent, 90, None).await.unwrap();
    switch_of(&mut ws, &agent, 91, Some(&thread)).await.unwrap();
    let read = setup_permissions(&reply(&mut ws, &agent, "show setup").await);
    assert_eq!(read["sandbox"], serde_json::json!({"type": "readOnly", "networkAccess": false}));
    codex_config_ok(&mut ws, &agent, 8, "sandbox", "workspace-write").await;
    let expected = serde_json::json!({"type": "workspaceWrite", "networkAccess": true,
        "writableRoots": ["/tmp/wheel-extra-root"], "excludeTmpdirEnvVar": true, "excludeSlashTmp": true});
    for _ in 0..2 {
        let permissions = setup_permissions(&reply(&mut ws, &agent, "show setup").await);
        assert_eq!(permissions["sandbox"], expected);
        assert_eq!(permissions["approvalsReviewer"], "user");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_reviewer_survives_resume_process_restart_and_pane_persistence() {
    let dir = Scratch::new("codex-reviewer-persistence");
    let state_file = dir.0.join("spaces.json");
    let fake = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let (url, _, first) = start_daemon_with(fake, Some(state_file.clone())).await;
    let agent = codex_agent(&url).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 1).await;
    let text = reply(&mut ws, &agent, "show setup").await;
    assert_eq!(setup_permissions(&text)["approvalsReviewer"], "auto_review");
    let thread = saved_conversation(&state_file).unwrap();
    // Change the reviewer without another turn: Codex must save it immediately.
    codex_config_ok(&mut ws, &agent, 2, "reviewer", "user").await;
    switch_of(&mut ws, &agent, 3, None).await.unwrap();
    let options = config_of(&mut ws, &agent, 4).await;
    assert_eq!(current(&options, "reviewer"), "auto_review", "a new chat inherits its default reviewer");
    codex_config_ok(&mut ws, &agent, 8, "mode", "never").await;
    reply(&mut ws, &agent, "show setup").await;
    switch_of(&mut ws, &agent, 5, Some(&thread)).await.unwrap();
    let options = config_of(&mut ws, &agent, 6).await;
    assert_eq!(current(&options, "reviewer"), "user");
    assert_eq!(current(&options, "mode"), "on-request", "resume must not copy another chat's policy");
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    assert_eq!(saved["spaces"][0]["root"]["approvals_reviewer"], "user");
    first.abort();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let stopped: serde_json::Value = serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    assert_eq!(stopped["spaces"][0]["root"]["approvals_reviewer"], "user", "{stopped}");
    let (url, _, second) = start_daemon_with(fake, Some(state_file)).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 7).await;
    let permissions = setup_permissions(&reply(&mut ws, &agent, "show setup").await);
    assert_eq!(permissions["approvalsReviewer"], "user");
    assert_eq!(permissions["approvalPolicy"], "on-request");
    second.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_inherits_granular_policy_and_preserves_named_permission_profiles() {
    let dir = Scratch::new("codex-profile-inheritance");
    let state_file = dir.0.join("spaces.json");
    let fake = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let (url, _, daemon) = start_daemon_with(fake, Some(state_file.clone())).await;
    std::fs::write(dir.0.join("codex-home/config.toml"), r#"
approvals_reviewer = "user"
default_permissions = "restricted"
[approval_policy.granular]
sandbox_approval = true
rules = false
mcp_elicitations = true
request_permissions = false
skill_approval = true
"#).unwrap();
    let agent = codex_agent(&url).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 1).await;
    let options = config_of(&mut ws, &agent, 2).await;
    assert_eq!(current(&options, "reviewer"), "user");
    assert_eq!(current(&options, "permissions"), "restricted");
    assert!(!options.iter().any(|o| o.id == "sandbox"));
    let permissions = setup_permissions(&reply(&mut ws, &agent, "show setup").await);
    assert_eq!(permissions["activePermissionProfile"]["id"], "restricted");
    assert_eq!(permissions["approvalPolicy"]["granular"]["rules"], false);
    assert_eq!(permissions["approvalPolicy"]["granular"]["sandbox_approval"], true);
    let thread = saved_conversation(&state_file).unwrap();
    let config_file = dir.0.join("codex-home/config.toml");
    let config = std::fs::read_to_string(&config_file).unwrap();
    std::fs::write(&config_file, config.replace("default_permissions = \"restricted\"\n", "")).unwrap();
    switch_of(&mut ws, &agent, 4, None).await.unwrap();
    let options = config_of(&mut ws, &agent, 5).await;
    assert!(options.iter().any(|o| o.id == "sandbox"));
    assert!(!options.iter().any(|o| o.id == "permissions"));
    assert!(layout(&url).await["spaces"][0]["root"]["permission_profile"].is_null());
    switch_of(&mut ws, &agent, 6, Some(&thread)).await.unwrap();
    let options = config_of(&mut ws, &agent, 7).await;
    assert_eq!(current(&options, "permissions"), "restricted", "resume retains the destination's profile");
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    assert_eq!(saved["spaces"][0]["root"]["permission_profile"], "restricted");
    assert!(saved["spaces"][0]["root"]["sandbox"].is_null());
    daemon.abort();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (url, _, again) = start_daemon_with(fake, Some(state_file)).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 3).await;
    let permissions = setup_permissions(&reply(&mut ws, &agent, "show setup").await);
    assert_eq!(permissions["activePermissionProfile"]["id"], "restricted");
    assert!(permissions["approvalPolicy"]["granular"].is_object());
    again.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_keeps_a_trust_derived_policy_without_persisting_a_retired_explicit_choice() {
    let dir = Scratch::new("codex-derived-policy");
    let state_file = dir.0.join("spaces.json");
    let fake = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let (url, _, first) = start_daemon_with(fake, Some(state_file.clone())).await;
    std::fs::write(dir.0.join("codex-home/config.toml"), "fake_derived_untrusted = true\n").unwrap();
    let agent = codex_agent(&url).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 1).await;
    let options = config_of(&mut ws, &agent, 2).await;
    assert_eq!(current(&options, "mode"), "untrusted");
    let mode = options.iter().find(|o| o.id == "mode").unwrap();
    if let wheel_proto::ConfigKind::Select { choices, .. } = &mode.kind {
        assert!(!choices.iter().any(|c| c.value == "untrusted"));
    }
    let permissions = setup_permissions(&reply(&mut ws, &agent, "show setup").await);
    assert_eq!(permissions["approvalPolicy"], "untrusted");
    assert!(layout(&url).await["spaces"][0]["root"]["permission_mode"].is_null());
    first.abort();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (url, _, second) = start_daemon_with(fake, Some(state_file)).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 3).await;
    let permissions = setup_permissions(&reply(&mut ws, &agent, "show setup").await);
    assert_eq!(permissions["approvalPolicy"], "untrusted");
    second.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_resume_uses_complete_backend_settings_instead_of_cached_pane_modes() {
    let dir = Scratch::new("codex-native-settings-win");
    let state_file = dir.0.join("spaces.json");
    let fake = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let (url, _, first) = start_daemon_with(fake, Some(state_file.clone())).await;
    std::fs::write(dir.0.join("codex-home/config.toml"), "default_permissions = \"before\"\n").unwrap();
    let agent = codex_agent(&url).await;
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 1).await;
    reply(&mut ws, &agent, "show setup").await;
    let thread = saved_conversation(&state_file).unwrap();
    first.abort();
    tokio::time::sleep(Duration::from_millis(300)).await;
    // Another native view changed these settings after Wheel saved its pane. The runtime policy
    // deliberately differs from configured defaults, so replaying a mode string loses its fields.
    let expected = edit_codex_permissions(&dir.0.join("codex-home"), &thread, |settings| {
        settings["approvalPolicy"] = serde_json::json!("never");
        settings["approvalsReviewer"] = serde_json::json!("user");
        settings["activePermissionProfile"] = serde_json::Value::Null;
        settings["sandbox"] = serde_json::json!({"type": "workspaceWrite", "networkAccess": false,
            "writableRoots": ["/tmp/runtime-only-root"], "excludeTmpdirEnvVar": false, "excludeSlashTmp": false});
    });
    let (url, _, second) = start_daemon_with(fake, Some(state_file)).await;
    let mut ws = connect(&url).await;
    transcript_when(&mut ws, &agent, |events| events.len() >= 4).await;
    let actual = setup_permissions(&reply(&mut ws, &agent, "show setup").await);
    assert_eq!(actual, expected);
    let pane = layout(&url).await["spaces"][0]["root"].clone();
    assert!(pane["permission_profile"].is_null(), "{pane}");
    assert_eq!(pane["sandbox"], "workspace-write");
    assert_eq!(pane["approvals_reviewer"], "user");
    second.abort();
}

/// Send `pane_reload` `msg` (its `req` is `req`) to a busy agent's pane; returns the turn its
/// reload waits in the queue as.
async fn reload_queued(ws: &mut Ws, msg: ClientMsg, req: u64) -> u64 {
    send(ws, msg).await;
    loop {
        match recv(ws).await {
            ServerMsg::AgentQueued { req: r, turn, .. } if r == req => return turn,
            ServerMsg::Ok { req: r } if r == req => panic!("reload {req} ran at once"),
            ServerMsg::Error { req: Some(r), message, .. } if r == req => panic!("reload {req} failed: {message}"),
            _ => {}
        }
    }
}

/// The agent the first pane names once it no longer names `old`, read from the layout and then
/// from each layout the daemon sends after it.
async fn agent_after(url: &str, old: &str) -> String {
    let mut ws = connect(url).await;
    send(&mut ws, ClientMsg::Status { req: Some(9006) }).await;
    loop {
        let (ServerMsg::Status { spaces, .. } | ServerMsg::Spaces { spaces, .. }) = recv(&mut ws).await else {
            continue;
        };
        let named = serde_json::json!(spaces)[0]["root"]["agent"].as_str().unwrap_or_default().to_string();
        if !named.is_empty() && named != old {
            return named;
        }
    }
}

/// A reload asked while a turn runs waits in the agent's queue as a turn of its own: taken back by
/// `agent_unsend` and `agent_clear_queue`, one at a time, and run at once by `agent_send_now`.
/// When its turn comes the agent starts again with the reload's values, and the message queued
/// behind it runs in the new agent; the one queued before it ran in the old.
#[tokio::test(flavor = "multi_thread")]
async fn a_reload_asked_during_a_turn_waits_in_the_queue() {
    let dir = Scratch::new("agent-reload-queued");
    let (url, _state_file, agent) = agent_with_store(&dir.0).await;
    let pane = layout(&url).await["spaces"][0]["root"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 900).await;
    let home = dir.0.join("queued-home").display().to_string();
    let reload = |req: u64, set: &[(&str, &str)], unset: &[&str]| ClientMsg::PaneReload {
        req: Some(req),
        pane: pane.clone(),
        set: set.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        unset: unset.iter().map(|n| n.to_string()).collect(),
    };
    let with_home = |req: u64| reload(req, &[("CLAUDE_CONFIG_DIR", &home)], &[]);

    // Turn 1 waits on a permission; a reload asked now waits behind it, shown in the queue.
    queue(&mut ws, &agent, "needs permission", 901).await;
    let perm = next_perm(&mut ws).await;
    let turn = reload_queued(&mut ws, with_home(902), 902).await;
    let shown = attach(&mut ws, &agent, 903).await;
    let reloads: Vec<_> = shown
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Reload { turn, text } => Some((*turn, text.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(reloads.len(), 1, "{shown:?}");
    assert_eq!(reloads[0].0, turn);
    assert_eq!(reloads[0].1, "Switch to queued-home", "{reloads:?}");

    // One reload waits at a time; `agent_unsend` takes it back.
    let refused = ok_or_error(&mut ws, with_home(904), 904).await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if message.contains("has a reload waiting")),
        "{refused:?}"
    );
    let unsend = ClientMsg::AgentUnsend { req: Some(905), agent: agent.clone(), turn };
    assert_eq!(unsend_and_retract(&mut ws, unsend, 905, turn).await, ServerMsg::Ok { req: 905 });

    // `agent_clear_queue` takes it back with the messages.
    let turn = reload_queued(&mut ws, with_home(906), 906).await;
    let clear = ClientMsg::AgentClearQueue { req: Some(907), agent: agent.clone() };
    assert_eq!(unsend_and_retract(&mut ws, clear, 907, turn).await, ServerMsg::Ok { req: 907 });
    let shown = attach(&mut ws, &agent, 908).await;
    assert!(!shown.iter().any(|e| matches!(e, AgentEvent::Reload { .. })), "{shown:?}");

    // A message before the reload and one after it. The turn ends, the queued message before the
    // reload runs in the old agent, then the pane's agent starts again with the picked home.
    queue(&mut ws, &agent, "show setup before", 909).await;
    reload_queued(&mut ws, with_home(910), 910).await;
    queue(&mut ws, &agent, "show setup after", 911).await;
    send(
        &mut ws,
        ClientMsg::PermAnswer {
            req: None,
            id: perm.id,
            choice: "allow".into(),
        },
    )
    .await;
    // The message before the reload answers in the old agent, under the home it started with.
    // Its reply streams in chunks: read them until the line naming the home is whole.
    let mut streamed = String::new();
    let before = loop {
        if let ServerMsg::Agent { agent: from, event: StampedEvent { event: AgentEvent::Text { text }, .. }, .. } = recv(&mut ws).await {
            if from == agent {
                streamed.push_str(&text);
            }
        }
        if let Some((_, rest)) = streamed.split_once("setup: config_dir=") {
            if let Some((line, _)) = rest.split_once('\n') {
                break line.to_string();
            }
        }
    };
    assert!(!before.contains("queued-home"), "{before}");
    let reloaded = agent_after(&url, &agent).await;
    let listed = layout(&url).await;
    assert_eq!(listed["spaces"][0]["root"]["env"]["CLAUDE_CONFIG_DIR"], home.as_str(), "{listed}");
    // The message after it runs in the new agent, under the picked home.
    let events = transcript_when(&mut ws, &reloaded, |events| {
        events.iter().any(|e| matches!(e, AgentEvent::Text { text } if text.contains("setup: config_dir=") && text.contains("show setup after")))
    })
    .await;
    assert!(
        events.iter().any(|e| matches!(e, AgentEvent::User { text, .. } if text == "show setup after")),
        "{events:?}"
    );
    let after = events.iter().find_map(|e| match e {
        AgentEvent::Text { text } if text.contains("setup: config_dir=") && text.contains("show setup after") => Some(text.as_str()),
        _ => None,
    });
    assert!(after.is_some_and(|t| t.contains(&format!("config_dir={home}\n"))), "{events:?}");

    // `agent_send_now` runs a queued reload at once: the turn running is interrupted. A message
    // sent before the reload is never lost: an agent that takes messages mid-turn (as Claude Code
    // does) holds it and answers it before the reload, else it goes to the new agent.
    attach(&mut ws, &reloaded, 912).await;
    queue(&mut ws, &reloaded, "needs permission", 913).await;
    next_perm(&mut ws).await;
    queue(&mut ws, &reloaded, "ahead of the reload", 916).await;
    let turn = reload_queued(&mut ws, reload(914, &[], &["CLAUDE_CONFIG_DIR"]), 914).await;
    send(&mut ws, ClientMsg::AgentSendNow { req: Some(915), agent: reloaded.clone(), turn }).await;
    // The old agent's reply may arrive ahead of the `ok`: keep what it says.
    let mut said = String::new();
    loop {
        match recv(&mut ws).await {
            ServerMsg::Ok { req: 915 } => break,
            ServerMsg::Error { req: Some(915), message, .. } => panic!("{message}"),
            ServerMsg::Agent { agent: from, event: StampedEvent { event: AgentEvent::Text { text }, .. }, .. } if from == reloaded => said.push_str(&text),
            _ => {}
        }
    }
    let again = agent_after(&url, &reloaded).await;
    assert_ne!(again, agent);
    let listed = layout(&url).await;
    assert!(listed["spaces"][0]["root"].get("env").is_none(), "{listed}");
    // The old agent answers the message, or the new one does: read both until it is answered.
    send(&mut ws, ClientMsg::AgentAttach { req: Some(917), agent: again.clone() }).await;
    while !said.contains("echo: ahead of the reload") {
        match recv(&mut ws).await {
            ServerMsg::AgentAttached { req: Some(917), events, .. } => {
                said.extend(events.into_iter().filter_map(|e| match e.event {
                    AgentEvent::Text { text } => Some(text),
                    _ => None,
                }))
            }
            ServerMsg::Agent { agent: from, event: StampedEvent { event: AgentEvent::Text { text }, .. }, .. } if from == reloaded || from == again => said.push_str(&text),
            _ => {}
        }
    }
}

/// Sent now while a message waits ahead of it, a queued reload takes that message to the new
/// agent: Codex queues a message sent during a turn rather than taking it in, so it is still in the
/// queue when the reload's turn comes.
#[tokio::test(flavor = "multi_thread")]
async fn a_reload_sent_now_takes_the_messages_ahead_of_it_to_the_new_agent() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let (_, pane) = space(&url, "/tmp").await;
    let agent = start_agent_as(&url, &pane, None, Some("codex")).await;
    attach(&mut ws, &agent, 1).await;
    queue(&mut ws, &agent, "permission", 2).await;
    perm_from(&mut ws, &agent).await;
    queue(&mut ws, &agent, "ahead", 3).await;
    let reload = ClientMsg::PaneReload { req: Some(4), pane: pane.clone(), set: Default::default(), unset: Vec::new() };
    let turn = reload_queued(&mut ws, reload, 4).await;
    let now = ClientMsg::AgentSendNow { req: Some(5), agent: agent.clone(), turn };
    assert_eq!(ok_or_error(&mut ws, now, 5).await, ServerMsg::Ok { req: 5 });
    let mut again = None;
    for _ in common::until_hung() {
        let listed = layout(&url).await;
        let named = listed["spaces"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|s| s["root"]["id"] == pane.as_str())
            .and_then(|s| s["root"]["agent"].as_str())
            .map(str::to_string);
        if named.as_deref().is_some_and(|n| n != agent) {
            again = named;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let again = again.expect("the pane names a new agent");
    transcript_when(&mut ws, &again, |events| {
        events.iter().any(|e| matches!(e, AgentEvent::Text { text } if text.contains("echo: ahead")))
    })
    .await;
}

/// `pane_reload` on an agent pane queues while a turn runs; between turns it ends the agent and
/// starts a new one, under a new name, on the same conversation, which carries on.
#[tokio::test(flavor = "multi_thread")]
async fn a_reloaded_agent_pane_carries_on_its_conversation() {
    let dir = Scratch::new("agent-reload");
    let (url, state_file, agent) = agent_with_store(&dir.0).await;
    let pane = layout(&url).await["spaces"][0]["root"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let mut ws = connect(&url).await;
    attach(&mut ws, &agent, 900).await;
    let reload = |req: u64| ClientMsg::PaneReload {
        req: Some(req),
        pane: pane.clone(),
        set: Default::default(),
        unset: Vec::new(),
    };

    // A turn waiting on a permission keeps the agent busy: the reload waits in the queue, and is
    // taken back.
    send(
        &mut ws,
        ClientMsg::AgentSend {
            req: Some(901),
            agent: agent.clone(),
            text: "needs permission".into(),
        },
    )
    .await;
    let perm = next_perm(&mut ws).await;
    let turn = reload_queued(&mut ws, reload(902), 902).await;
    let unsend = ClientMsg::AgentUnsend { req: Some(910), agent: agent.clone(), turn };
    assert_eq!(unsend_and_retract(&mut ws, unsend, 910, turn).await, ServerMsg::Ok { req: 910 });
    send(
        &mut ws,
        ClientMsg::PermAnswer {
            req: None,
            id: perm.id,
            choice: "allow".into(),
        },
    )
    .await;
    transcript_when(&mut ws, &agent, |events| {
        events.iter().any(
            |e| matches!(e, AgentEvent::TurnEnd { stop_reason, .. } if stop_reason == "end_turn"),
        )
    })
    .await;
    let before = saved_conversation(&state_file);
    assert!(before.is_some(), "the first turn saved the conversation");

    // Between turns a new agent starts on the same conversation, and the pane names it.
    client_op(&mut ws, 903, reload(903)).await;
    let listed = layout(&url).await;
    let reloaded = listed["spaces"][0]["root"]["agent"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(reloaded, agent, "the pane names the new agent");
    attach(&mut ws, &reloaded, 904).await;
    let text = reply(&mut ws, &reloaded, "after reload").await;
    assert_eq!(text, "echo: after reload");
    let events = attach(&mut ws, &reloaded, 905).await;
    assert!(
        events.contains(&AgentEvent::TurnStart { turn: 2 }),
        "the second turn follows the first in one conversation: {events:?}"
    );
    assert_eq!(saved_conversation(&state_file), before);

    // `set` picks values the pane saves, its home among them; `unset` drops them again.
    let home = dir.0.join("picked-home").display().to_string();
    let with_env = |req: u64, set: &[(&str, &str)], unset: &[&str]| ClientMsg::PaneReload {
        req: Some(req),
        pane: pane.clone(),
        set: set.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        unset: unset.iter().map(|n| n.to_string()).collect(),
    };
    client_op(&mut ws, 906, with_env(906, &[("CLAUDE_CONFIG_DIR", &home), ("RELOAD_PICK_TEST", "x")], &[])).await;
    let listed = layout(&url).await;
    let root = &listed["spaces"][0]["root"];
    assert_eq!(root["env"]["CLAUDE_CONFIG_DIR"], home.as_str(), "{root}");
    assert_eq!(root["env"]["RELOAD_PICK_TEST"], "x", "{root}");
    let picked = root["agent"].as_str().unwrap().to_string();
    attach(&mut ws, &picked, 907).await;
    assert_eq!(reply(&mut ws, &picked, "in the new home").await, "echo: in the new home");
    client_op(&mut ws, 908, with_env(908, &[], &["CLAUDE_CONFIG_DIR", "RELOAD_PICK_TEST"])).await;
    let listed = layout(&url).await;
    assert!(listed["spaces"][0]["root"].get("env").is_none(), "{listed}");
}

/// Every space as `status` lists it.
async fn spaces_now(ws: &mut Ws) -> Vec<wheel_proto::SpaceInfo> {
    send(ws, ClientMsg::Status { req: Some(97) }).await;
    loop {
        if let ServerMsg::Status { req: Some(97), spaces, .. } = recv(ws).await {
            return spaces;
        }
    }
}

/// Make a mirror of `source` in `space`; the daemon's reply as it came.
async fn mirror_reply(ws: &mut Ws, req: u64, source: &str, space: &str) -> Result<String, String> {
    send(ws, ClientMsg::PaneMirror { req: Some(req), source: source.into(), space: space.into() }).await;
    loop {
        match recv(ws).await {
            ServerMsg::Created { req: r, id, .. } if r == req => return Ok(id),
            ServerMsg::Error { req: Some(r), message, .. } if r == req => return Err(message),
            _ => {}
        }
    }
}

async fn set_kind(ws: &mut Ws, req: u64, pane: &str, kind: wheel_proto::NewPaneKind, url: Option<&str>) {
    client_op(
        ws,
        req,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(req),
            pane: pane.into(),
            kind,
            artifact: None,
            scope: None,
            url: url.map(String::from),
            plugin: None,
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mirror_shows_its_terminal_source_takes_input_and_closes_with_it() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let (_, source) = space(&url, "/tmp").await;
    set_kind(&mut ws, 1, &source, wheel_proto::NewPaneKind::Terminal, None).await;
    let wheel_proto::PaneKind::Terminal { term, .. } = pane_kind(&mut ws, &source).await else {
        panic!("not a terminal")
    };
    let mut shell = term_attach(&url, &term).await;
    type_line(&mut shell, "echo before-mirror").await;
    output_until(&mut shell, "before-mirror\r\n").await;

    // Case 1: the mirror goes in another space's lone empty pane and shows the source's screen.
    let (other, empty) = space(&url, "/tmp").await;
    let mirror = mirror_reply(&mut ws, 2, &source, &other).await.unwrap();
    assert_eq!(mirror, empty, "the mirror takes the space's lone empty pane");
    let spaces = spaces_now(&mut ws).await;
    let (shown, kind) = wheel_proto::shown_pane(&spaces, &mirror).unwrap();
    assert_eq!(shown, source);
    let wheel_proto::PaneKind::Terminal { term: through, .. } = kind else { panic!("{kind:?}") };
    assert_eq!(through, &term);
    let mut seen = term_attach(&url, through).await;
    assert!(output_until(&mut seen, "before-mirror").await.contains("before-mirror"));

    // Case 2 and 3: typed through the mirror, the line reaches the source, and both show its output.
    type_line(&mut seen, "echo typed-in-mirror").await;
    assert!(output_until(&mut shell, "typed-in-mirror\r\n").await.contains("typed-in-mirror"));
    assert!(output_until(&mut seen, "typed-in-mirror\r\n").await.contains("typed-in-mirror"));

    // Case 7: the listing carries the source and nothing else.
    let layout = layout(&url).await;
    let leaf = layout["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == other.as_str())
        .unwrap()["root"]
        .clone();
    assert_eq!(leaf["kind"], "mirror");
    assert_eq!(leaf["source"], source.as_str());
    let mut fields: Vec<&str> = leaf
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    fields.sort_unstable();
    assert_eq!(
        fields,
        ["cwd", "id", "kind", "node", "source"],
        "a mirror holds its directory, no screen, transcript or page"
    );

    // A mirror of a mirror is refused.
    let refused = mirror_reply(&mut ws, 3, &mirror, &other).await.unwrap_err();
    assert!(refused.contains("is a mirror"), "{refused}");

    // Case 8: closing the source closes the mirror.
    client_op(&mut ws, 4, ClientMsg::PaneClose { req: Some(4), pane: source.clone(), force: false }).await;
    let spaces = spaces_now(&mut ws).await;
    assert!(
        spaces.iter().all(|s| !s.site_of(&mirror).is_some()),
        "the mirror closed with its source"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mirror_of_an_agent_streams_its_transcript_and_sends_and_answers_for_it() {
    let url = start_daemon().await;
    let (source, agent) = agent_pane(&url, Some("hello")).await;
    let (other, _) = space(&url, "/tmp").await;
    let mut ws = connect(&url).await;
    let mirror = mirror_reply(&mut ws, 1, &source, &other).await.unwrap();

    // Case 4: attached by the mirror's id, the transcript is the source agent's.
    let events = attach(&mut ws, &mirror, 2).await;
    assert!(
        events.iter().any(|e| matches!(e, AgentEvent::TurnEnd { turn: 1, .. })),
        "{events:?}"
    );
    send(&mut ws, ClientMsg::AgentSend { req: Some(5), agent: mirror.clone(), text: "again".into() }).await;
    let text = turn_text(&mut ws).await;
    assert!(!text.is_empty(), "the source agent answered a message sent to its mirror");

    // Case 5: a permission request answered through the mirror answers the source's.
    send(&mut ws, ClientMsg::AgentSend { req: Some(3), agent: mirror.clone(), text: "needs permission".into() }).await;
    let perm = next_perm(&mut ws).await;
    assert_eq!(perm.agent, agent);
    client_op(&mut ws, 4, ClientMsg::PermAnswer { req: Some(4), id: perm.id.clone(), choice: "allow".into() }).await;
    let text = turn_text(&mut ws).await;
    assert!(text.contains("permission: allow"), "{text:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mirror_of_a_browser_pane_resolves_to_its_page() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let (_, source) = space(&url, "/tmp").await;
    set_kind(&mut ws, 1, &source, wheel_proto::NewPaneKind::Browser, Some("https://example.com/")).await;
    let (other, first) = space(&url, "/tmp").await;
    set_kind(&mut ws, 2, &first, wheel_proto::NewPaneKind::Terminal, None).await;
    // Case 6: in a space that holds a pane already, the mirror splits it and shows the same page.
    let mirror = mirror_reply(&mut ws, 3, &source, &other).await.unwrap();
    assert_ne!(mirror, first);
    let spaces = spaces_now(&mut ws).await;
    let (shown, kind) = wheel_proto::shown_pane(&spaces, &mirror).unwrap();
    assert_eq!(shown, source);
    assert!(matches!(kind, wheel_proto::PaneKind::Browser { url, .. } if url == "https://example.com/"), "{kind:?}");
    // A pane cannot mirror itself, even as its space's lone empty pane.
    let (lone_space, lone) = space(&url, "/tmp").await;
    let refused = mirror_reply(&mut ws, 5, &lone, &lone_space).await.unwrap_err();
    assert!(refused.contains("cannot mirror itself"), "{refused}");
    // Closing the source's whole space takes the mirror too.
    let source_space = spaces.iter().find(|s| s.site_of(&source).is_some()).unwrap().id.clone();
    client_op(&mut ws, 4, ClientMsg::SpaceClose { req: Some(4), id: source_space, if_empty: false }).await;
    let spaces = spaces_now(&mut ws).await;
    assert!(spaces.iter().all(|s| !s.site_of(&mirror).is_some()));
    assert!(spaces.iter().any(|s| s.site_of(&first).is_some()), "the space's other pane stays");
}

/// The JSON events the machine hook of `hooks_reach_their_commands` logged, one per line.
fn hook_log(path: &std::path::Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Wait until `path`'s log holds an event `event` about `agent`, and return it.
async fn hook_logged(path: &std::path::Path, event: &str, agent: &str) -> serde_json::Value {
    for _ in common::until_hung() {
        if let Some(found) = hook_log(path).into_iter().find(|e| e["event"] == event && e["agent"] == agent) {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no {event} event for {agent} in {}: {:?}", path.display(), hook_log(path));
}

/// `agent_events_follow` (wheel-2aln.7): a connection with no pane hears every agent's
/// turn_start and turn_end as the JSON a hook reads, turn_start while the turn still runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_pane_less_connection_follows_every_agent_event() {
    let (url, _, _daemon) = start_daemon_with(env!("CARGO_BIN_EXE_wheel-fake-agent"), None).await;
    let mut ws = connect(&url).await;
    let ok = client_op(&mut ws, 1, ClientMsg::AgentEventsFollow { req: Some(1) }).await;
    assert!(matches!(ok, ServerMsg::Ok { req: 1 }), "{ok:?}");
    let (space_id, pane) = space(&url, "/tmp").await;
    let (held, release) = hold_until();
    let agent = start_agent(&url, &pane, Some(&held)).await;
    let mut seen = Vec::new();
    while seen.len() < 2 {
        if let ServerMsg::AgentEventsLine { req: 1, event } = recv(&mut ws).await {
            if event["agent"] == agent.as_str() {
                assert_eq!((event["pane"].as_str(), event["space"].as_str()), (Some(pane.as_str()), Some(space_id.as_str())), "{event}");
                seen.push(event["event"].as_str().unwrap_or_default().to_string());
                // The turn cannot end before this, so turn_start was not held back to its end.
                if seen.len() == 1 {
                    std::fs::write(&release, "").unwrap();
                }
            }
        }
    }
    assert_eq!(seen, ["turn_start", "turn_end"]);
}

/// Decide hooks for different permission requests run at the same time (wheel-qdrj.9): one hook
/// still running on one request leaves another request's answer unheld.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_decide_hook_holds_up_only_the_request_it_is_deciding() {
    let (url, _, daemon) = start_daemon_with(env!("CARGO_BIN_EXE_wheel-fake-agent"), None).await;
    let machine = daemon.state().machine_file();
    let (_, slow_pane) = space(&url, "/tmp").await;
    let (_, quick_pane) = space(&url, "/tmp").await;
    let slow = start_agent(&url, &slow_pane, Some("hello")).await;
    let quick = start_agent(&url, &quick_pane, Some("hello")).await;
    let mut toml = std::fs::read_to_string(&machine).unwrap_or_default();
    // Held for the first agent's request, by its name in the event, quick for the other's.
    let (_, release) = hold_until();
    let holding = release.with_extension("holding");
    toml.push_str(&format!(
        "\n[[hook]]\non = \"permission\"\nrun = 'asked=$(cat); case \"$asked\" in *\\\"{slow}\\\"*) echo $$ > {holding}; while [ ! -e {release} ]; do sleep 0.05; done;; esac; echo allow'\ndecide = true\n",
        holding = holding.display(),
        release = release.display()
    ));
    std::fs::write(&machine, toml).unwrap();
    let mut ws = connect(&url).await;
    attach_and_send(&mut ws, &slow, "needs permission").await;
    let slow_perm = loop {
        if let ServerMsg::PermRequested { perm } = recv(&mut ws).await {
            break perm;
        }
    };
    let pid = loop {
        if let Some(pid) = std::fs::read_to_string(&holding).ok().and_then(|p| p.trim().parse::<u32>().ok()) {
            break pid;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let mut ws = connect(&url).await;
    attach_and_send(&mut ws, &quick, "needs permission").await;
    let quick_perm = loop {
        if let ServerMsg::PermRequested { perm } = recv(&mut ws).await {
            if perm.id != slow_perm.id {
                break perm;
            }
        }
    };
    loop {
        if let ServerMsg::PermResolved { id, .. } = recv(&mut ws).await {
            if id == quick_perm.id {
                break;
            }
        }
    }
    assert!(alive(pid), "the quick request waited behind the slow hook, which is over");
    std::fs::write(&release, "").unwrap();
}

/// `[[hook]]` (wheel-zxts.2): a machine hook's command gets every agent's turn_end, permission and
/// fail events as JSON on stdin, each first written into its inbox through tmp/ into new/; a
/// machine decide hook's `allow` answers the request, and `ask` leaves it waiting for the person,
/// whatever a project's decide hook prints.
#[tokio::test(flavor = "multi_thread")]
async fn hooks_reach_their_commands_and_a_decide_hook_answers() {
    let (url, _, daemon) = start_daemon_with(env!("CARGO_BIN_EXE_wheel-fake-agent"), None).await;
    let machine = daemon.state().machine_file();
    let machine_dir = machine.parent().unwrap().to_path_buf();
    let inbox = machine_dir.join("hook-inbox");
    let log = machine_dir.join("machine.log");
    let _ = std::fs::remove_dir_all(&inbox);
    let _ = std::fs::remove_file(&log);
    let project = std::env::temp_dir().join(format!("wheel-hook-project-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&project);
    std::fs::create_dir_all(&project).unwrap();
    let mut toml = std::fs::read_to_string(&machine).unwrap_or_default();
    toml.push_str(&format!(
        "\n[[hook]]\non = [\"turn_end\", \"permission\", \"fail\"]\nrun = '{{ tr -d \"\\n\"; echo; }} >> machine.log'\ninbox = \"{}\"\n\n[[hook]]\non = \"permission\"\nrun = 'cat > asked.json; cat decision'\ndecide = true\n",
        inbox.display()
    ));
    std::fs::write(&machine, toml).unwrap();
    std::fs::write(machine_dir.join("decision"), "allow\n").unwrap();
    // The agents in a space can write its project's file, so its decide hook never decides.
    std::fs::write(project.join("wheel.toml"), "[[hook]]\non = \"permission\"\nrun = 'cat > asked.json; echo allow'\ndecide = true\n").unwrap();

    // 1. Each agent's turn end reaches the machine hook, through its inbox.
    let (_, pane) = space(&url, project.to_str().unwrap()).await;
    let (_, other_pane) = space(&url, "/tmp").await;
    let agent = start_agent(&url, &pane, Some("hello")).await;
    let other = start_agent(&url, &other_pane, Some("hello")).await;
    let ended = hook_logged(&log, "turn_end", &agent).await;
    assert_eq!((ended["pane"].as_str(), ended["text"].as_str()), (Some(pane.as_str()), Some(format!("{agent} finished its turn").as_str())), "{ended}");
    hook_logged(&log, "turn_end", &other).await;
    let new: Vec<_> = std::fs::read_dir(inbox.join("new")).unwrap().flatten().collect();
    assert!(new.len() >= 2, "one Maildir file per event: {new:?}");
    assert!(std::fs::read_dir(inbox.join("tmp")).unwrap().next().is_none(), "nothing stays in tmp");

    // 2. The machine's decide hook allows the request; the logging hook hears it too.
    let mut ws = connect(&url).await;
    attach_and_send(&mut ws, &agent, "needs permission").await;
    let perm = loop {
        if let ServerMsg::PermRequested { perm } = recv(&mut ws).await {
            break perm;
        }
    };
    let answered = tokio::time::timeout(common::HANG, async {
        loop {
            if let ServerMsg::PermResolved { id, choice } = recv(&mut ws).await {
                return (id, choice);
            }
        }
    })
    .await
    .expect("the decide hook answered within 10 s");
    assert_eq!(answered, (perm.id.clone(), perm.options.iter().find(|o| o.kind == "allow_once").unwrap().id.clone()), "the hook's allow answered it");
    let asked: serde_json::Value = serde_json::from_slice(&std::fs::read(machine_dir.join("asked.json")).unwrap()).unwrap();
    assert_eq!((asked["event"].as_str(), asked["perm"].as_str(), asked["request"]["title"].as_str()), (Some("permission"), Some(perm.id.as_str()), Some(perm.title.as_str())), "{asked}");
    assert_eq!(hook_logged(&log, "permission", &agent).await["perm"].as_str(), Some(perm.id.as_str()));

    // 3. `ask` leaves the request to the person, though the project's hook printed allow.
    std::fs::write(machine_dir.join("decision"), "ask\n").unwrap();
    let mut ws = connect(&url).await;
    attach_and_send(&mut ws, &agent, "needs permission").await;
    let waiting = loop {
        if let ServerMsg::PermRequested { perm } = recv(&mut ws).await {
            break perm;
        }
    };
    hook_logged(&log, "permission", &agent).await;
    for _ in common::until_hung() {
        let both = [machine_dir.join("asked.json"), project.join("asked.json")];
        if both.iter().all(|f| std::fs::read(f).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).is_some_and(|a| a["perm"] == waiting.id.as_str())) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let quiet = tokio::time::timeout(Duration::from_millis(800), async {
        loop {
            if let ServerMsg::PermResolved { id, .. } = recv(&mut ws).await {
                if id == waiting.id {
                    return;
                }
            }
        }
    })
    .await;
    assert!(quiet.is_err(), "ask leaves the request waiting");
    client_op(&mut ws, 2001, ClientMsg::PermAnswer { req: Some(2001), id: waiting.id.clone(), choice: "allow".into() }).await;

    // 4. An agent that dies is a fail event.
    let mut ws = connect(&url).await;
    attach_and_send(&mut ws, &other, "die now").await;
    let failed = hook_logged(&log, "fail", &other).await;
    assert!(failed["text"].as_str().unwrap().starts_with(&format!("{other} ")), "{failed}");
    common::remove(&project);
}

/// The controls `agent` offers, read from a fresh attach on a connection of its own.
async fn agent_config(url: &str, agent: &str) -> Vec<ConfigOption> {
    let mut ws = connect(url).await;
    send(
        &mut ws,
        ClientMsg::AgentAttach {
            req: Some(1),
            agent: agent.into(),
        },
    )
    .await;
    loop {
        if let ServerMsg::AgentAttached { config, .. } = recv(&mut ws).await {
            return config;
        }
    }
}

/// Subscribe to `feed` as the view at `address` and wait for the reply to `req`.
async fn feed_answer(ws: &mut Ws, address: &str, req: u64, feed: &str, params: serde_json::Value) -> ServerMsg {
    send(ws, ClientMsg::FeedSubscribe { req: Some(req), pane: address.into(), feed: feed.into(), params }).await;
    loop {
        match recv(ws).await {
            reply @ ServerMsg::FeedUpdate { req: Some(r), .. } if r == req => return reply,
            reply @ ServerMsg::Error { req: Some(r), .. } if r == req => return reply,
            _ => {}
        }
    }
}

/// `feed_subscribe` holds the spaces lock while it takes the feed hub's cells lock, and the hub runs a
/// pumped feed's start under cells; a start that read spaces deadlocked wheeld, so it answered nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reading_wheel_spaces_and_an_agents_footer_at_once_never_stops_wheeld_answering() {
    let dir = std::env::temp_dir().join(format!("wheel-feed-lock-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let inst = dir.join("inst");
    // A machine package whose pane reads both feeds, so a plugin address (no pane of its own) may.
    let package = inst.join("plugins/board");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("main.luau"), "-- board").unwrap();
    std::fs::write(
        package.join("wheel-plugin.toml"),
        "[plugin]\nid = \"board\"\nversion = \"1\"\n\n[[pane]]\nid = \"main\"\ntitle = \"Board\"\nscript = \"main.luau\"\nreads = [\"wheel.spaces\", \"wheel.agent.footer\"]\n",
    )
    .unwrap();
    // wheeld runs in this process, so a deadlock in it leaves this test's runtime waiting for a worker
    // that never stops, even after the test fails; a thread outside the runtime ends the run instead,
    // when the test does not finish (a timeout) or unwinds (the sender is dropped).
    let (finished, waiting) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if waiting.recv_timeout(common::HANG).is_err() {
            eprintln!("the feed lock test did not finish: if two feed subscribes deadlocked wheeld, its runtime cannot stop");
            // abort, not exit: exit runs handlers that wait on the locks the deadlocked threads hold.
            std::process::abort();
        }
    });
    let (url, _, _daemon) = start_daemon_with(env!("CARGO_BIN_EXE_wheel-fake-agent"), Some(inst.join("spaces.json"))).await;
    let agent = ready_agent(&url).await;
    let address = wheel_proto::plugin_address("board", "main");
    let (mut spaces_ws, mut footer_ws) = (connect(&url).await, connect(&url).await);
    // Each round reads feeds no one has read yet, so each subscribe starts its cell under the hub's lock.
    for round in 0..200u64 {
        let both = async {
            tokio::join!(
                feed_answer(&mut spaces_ws, &address, 1 + round * 2, "wheel.spaces", serde_json::json!({"round": round})),
                feed_answer(&mut footer_ws, &address, 2 + round * 2, "wheel.agent.footer", serde_json::json!({"agent": agent, "round": round})),
            )
        };
        let (spaces, footer) = tokio::time::timeout(common::HANG, both)
            .await
            .unwrap_or_else(|_| panic!("wheeld stopped answering in round {round}: two feed subscribes deadlocked"));
        assert!(matches!(spaces, ServerMsg::FeedUpdate { value: Some(_), .. }), "{spaces:?}");
        assert!(matches!(footer, ServerMsg::FeedUpdate { .. }), "{footer:?}");
    }
    let _ = finished.send(());
    common::remove(&dir);
}

/// `.wheel/agents` lists the agents found on the machine and `.wheel/agent`, what `.wheel/prompt.js`
/// sends, opens one as a new chat pane right of the page's pane, with the prompt as its first
/// message. An unknown agent, an empty prompt and a missing token open nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_opens_an_agent_chat_with_its_prompt_beside_its_own_pane() {
    let dir = Scratch::new("page-agent");
    let site = dir.0.join("site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.html"), "<p>prompt</p>").unwrap();
    std::fs::write(
        dir.0.join("wheel.toml"),
        format!("[artifacts.site]\npath = {:?}\n", site.display().to_string()),
    )
    .unwrap();
    let (url, addr) = start_daemon_at().await;
    let (_, pane) = space(&url, &dir.0.to_string_lossy()).await;
    let mut ws = connect(&url).await;
    let set = client_op(
        &mut ws,
        9100,
        ClientMsg::PaneSetKind {
            files: None,
            home: None,
            req: Some(9100),
            pane: pane.clone(),
            kind: wheel_proto::NewPaneKind::Web,
            artifact: Some("site".into()),
            scope: None,
            url: None,
            plugin: None,
        },
    )
    .await;
    assert!(!matches!(set, ServerMsg::Error { .. }), "{set:?}");
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let target = |leaf: &str| format!("/artifacts/{pane}/.wheel/{leaf}");

    let (status, script) = common::http(addr, "GET", &target("prompt.js"), &bearer, b"").await;
    assert_eq!(status, 200);
    assert!(script.contains("window.wheelPrompt"), "{script}");
    let (status, _) = common::http(addr, "GET", &target("agents"), "", b"").await;
    assert_ne!(status, 200, "the agent list needs the token");
    let (status, listed) = common::http(addr, "GET", &target("agents"), &bearer, b"").await;
    assert_eq!(status, 200, "{listed}");
    let listed: serde_json::Value = serde_json::from_str(&listed).unwrap();
    let names: Vec<&str> = listed.as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"claude"), "{listed}");

    let ask = |agent: &str, prompt: &str| serde_json::json!({ "agent": agent, "prompt": prompt }).to_string();
    let panes = |layout: &serde_json::Value| layout.to_string().matches("\"node\":\"pane\"").count();
    let before = panes(&layout(&url).await);
    let (status, _) = common::http(addr, "POST", &target("agent"), "", ask("claude", "hi").as_bytes()).await;
    assert_ne!(status, 200, "opening a chat needs the token");
    for (agent, prompt) in [("nosuch", "hi"), ("claude", "  ")] {
        let (status, body) = common::http(addr, "POST", &target("agent"), &bearer, ask(agent, prompt).as_bytes()).await;
        assert_eq!(status, 400, "{agent:?} {prompt:?}: {body}");
    }
    assert_eq!(panes(&layout(&url).await), before, "a refused request adds no pane");

    let (status, body) = common::http(addr, "POST", &target("agent"), &bearer, ask("claude", "settle wh-ahm").as_bytes()).await;
    assert_eq!(status, 200, "{body}");
    let opened = serde_json::from_str::<serde_json::Value>(&body).unwrap()["pane"].as_str().unwrap().to_string();
    let after = layout(&url).await;
    assert_eq!(panes(&after), before + 1, "{after}");
    let root = &after["spaces"][0]["root"];
    assert_eq!(root["node"], "split", "{root}");
    assert_eq!(root["axis"], "horizontal", "the chat opens beside the page, right of it (a left, b right): {root}");
    assert_eq!(root["a"]["id"], pane.as_str(), "{root}");
    assert_eq!(root["b"]["id"], opened.as_str(), "{root}");
    assert!(root["b"]["agent"].is_string(), "the new pane runs an agent: {root}");
    assert_eq!(root["b"]["pane_title"], "settle wh-ahm", "the prompt was its first message: {root}");
}

/// `pane_change_dir` on an agent pane starts a new agent of the same harness in the folder.
#[tokio::test(flavor = "multi_thread")]
async fn moving_an_agent_pane_to_a_folder_starts_a_new_agent_there() {
    let dir = Scratch::new("agent-move");
    let to = std::fs::canonicalize(&dir.0).unwrap().display().to_string();
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let (pane, agent) = agent_pane(&url, None).await;
    let unasked = ClientMsg::PaneChangeDir { req: Some(3), pane: pane.clone(), dir: to.clone(), force: false };
    assert!(matches!(ok_or_error(&mut ws, unasked, 3).await, ServerMsg::Error { .. }), "a live agent is not ended unasked");
    let move_to = ClientMsg::PaneChangeDir { req: Some(2), pane: pane.clone(), dir: to.clone(), force: true };
    assert_eq!(ok_or_error(&mut ws, move_to, 2).await, ServerMsg::Ok { req: 2 });
    let again = layout(&url).await["spaces"][0]["root"].clone();
    assert_eq!(again["kind"], "agent", "{again}");
    assert_ne!(again["agent"], agent.as_str(), "{again}");
    assert_eq!(again["cwd"], to.as_str(), "{again}");
}

/// What `agent_steps` answered: each step's words and state, or the error's message.
async fn steps_reply(ws: &mut Ws, req: u64, agent: &str, change: Option<wheel_proto::StepsChange>) -> Result<Vec<(String, String)>, String> {
    send(ws, ClientMsg::AgentSteps { req: Some(req), agent: agent.into(), change }).await;
    loop {
        match recv(ws).await {
            ServerMsg::AgentSteps { req: r, entries, .. } if r == req => return Ok(entries.into_iter().map(|e| (e.content, e.status)).collect()),
            ServerMsg::Error { req: Some(r), message, .. } if r == req => return Err(message),
            _ => {}
        }
    }
}

fn states(steps: &[(String, String)]) -> Vec<&str> {
    steps.iter().map(|(_, status)| status.as_str()).collect()
}

fn set_steps(steps: &[&str], at: usize) -> Option<wheel_proto::StepsChange> {
    Some(wheel_proto::StepsChange::Set { steps: steps.iter().map(|s| s.to_string()).collect(), at })
}

/// The steps a client attaching now is told.
async fn attached_steps(url: &str, agent: &str) -> Vec<String> {
    let mut ws = connect(url).await;
    send(&mut ws, ClientMsg::AgentAttach { req: Some(1), agent: agent.into() }).await;
    footer_until(&mut ws, agent, |_| true).await.steps.into_iter().map(|s| s.status).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn any_harness_lists_its_steps_and_a_finished_list_goes_with_the_next_message() {
    use wheel_proto::StepsChange;
    let (url, _, _daemon) = start_daemon_with(env!("CARGO_BIN_EXE_wheel-fake-agent"), None).await;
    let (_, pane) = space(&url, "/tmp").await;
    let claude = start_agent(&url, &pane, None).await;
    let codex = codex_agent(&url).await;
    let mut ws = connect(&url).await;
    for agent in [claude.as_str(), codex.as_str()] {
        send(&mut ws, ClientMsg::AgentAttach { req: Some(899), agent: agent.into() }).await;
        assert_eq!(steps_reply(&mut ws, 900, agent, None).await, Ok(vec![]));
        assert_eq!(steps_reply(&mut ws, 901, agent, Some(StepsChange::Next)).await, Err("no steps are set; name them first".into()));
        let set = steps_reply(&mut ws, 902, agent, set_steps(&["read", "edit", "test"], 2)).await.unwrap();
        assert_eq!(states(&set), ["completed", "in_progress", "pending"]);
        assert_eq!(attached_steps(&url, agent).await, ["completed", "in_progress", "pending"]);
        // An unfinished list stays through the next message; a finished one goes.
        reply(&mut ws, agent, "hello").await;
        assert_eq!(states(&steps_reply(&mut ws, 903, agent, None).await.unwrap()), ["completed", "in_progress", "pending"]);
        assert_eq!(states(&steps_reply(&mut ws, 904, agent, Some(StepsChange::Next)).await.unwrap()), ["completed", "completed", "in_progress"]);
        steps_reply(&mut ws, 905, agent, Some(StepsChange::Done)).await.unwrap();
        assert_eq!(attached_steps(&url, agent).await, ["completed"; 3]);
        reply(&mut ws, agent, "hello again").await;
        assert_eq!(steps_reply(&mut ws, 906, agent, None).await, Ok(vec![]));
        steps_reply(&mut ws, 907, agent, set_steps(&["one"], 1)).await.unwrap();
        assert_eq!(steps_reply(&mut ws, 908, agent, Some(StepsChange::Clear)).await, Ok(vec![]));
    }
    // Two agents' commands at once both count.
    steps_reply(&mut ws, 910, &claude, set_steps(&["a", "b", "c"], 1)).await.unwrap();
    let mut other = connect(&url).await;
    let (one, two) = tokio::join!(steps_reply(&mut ws, 911, &claude, Some(StepsChange::Next)), steps_reply(&mut other, 912, &claude, Some(StepsChange::Next)));
    assert!(one.is_ok() && two.is_ok());
    assert_eq!(states(&steps_reply(&mut ws, 913, &claude, None).await.unwrap()), ["completed", "completed", "in_progress"]);
    // A new conversation starts with none.
    send(&mut ws, ClientMsg::AgentConversationNew { req: Some(914), agent: claude.clone() }).await;
    while !matches!(recv(&mut ws).await, ServerMsg::Conversation { req: 914, .. }) {}
    assert_eq!(steps_reply(&mut ws, 915, &claude, None).await, Ok(vec![]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_list_goes_with_a_message_the_running_turn_takes_in() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let (_, pane) = space(&url, "/tmp").await;
    let agent = start_agent_as(&url, &pane, None, Some("codex")).await;
    attach(&mut ws, &agent, 1).await;
    queue(&mut ws, &agent, "work slowly", 2).await;
    until_turn_start(&mut ws, 1).await;
    let mut other = connect(&url).await;
    steps_reply(&mut other, 3, &agent, set_steps(&["read"], 1)).await.unwrap();
    steps_reply(&mut other, 4, &agent, Some(wheel_proto::StepsChange::Done)).await.unwrap();
    queue(&mut ws, &agent, "two", 5).await;
    assert_eq!(states(&steps_reply(&mut other, 6, &agent, None).await.unwrap()), ["completed"], "a message still waiting takes nothing away");
    let now = ClientMsg::AgentSendNow { req: Some(7), agent: agent.clone(), turn: 2 };
    assert_eq!(ok_or_error(&mut ws, now, 7).await, ServerMsg::Ok { req: 7 });
    events_until_ended(&mut ws, &[1, 2]).await;
    assert_eq!(steps_reply(&mut other, 8, &agent, None).await, Ok(vec![]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_wheeld_still_holds_an_agents_steps() {
    let dir = Scratch::new("agent-steps-restart");
    let state_file = dir.0.join("spaces.json");
    let command = env!("CARGO_BIN_EXE_wheel-fake-agent");
    let (url, _, first) = start_daemon_with(command, Some(state_file.clone())).await;
    let (_, pane) = space(&url, "/tmp").await;
    let agent = start_agent(&url, &pane, None).await;
    let mut ws = connect(&url).await;
    send(&mut ws, ClientMsg::AgentAttach { req: Some(919), agent: agent.clone() }).await;
    reply(&mut ws, &agent, "first task").await;
    steps_reply(&mut ws, 920, &agent, set_steps(&["read", "edit"], 2)).await.unwrap();
    drop(ws);
    first.abort();
    let (url, _, _second) = start_daemon_with(command, Some(state_file)).await;
    let mut ws = connect(&url).await;
    send(&mut ws, ClientMsg::AgentAttach { req: Some(920), agent: agent.clone() }).await;
    reply(&mut ws, &agent, "after restart").await;
    let steps = steps_reply(&mut ws, 921, &agent, Some(wheel_proto::StepsChange::Next)).await.unwrap();
    assert_eq!(states(&steps), ["completed", "completed"]);
}
