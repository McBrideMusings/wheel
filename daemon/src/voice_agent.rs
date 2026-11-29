//! The voice agent (ADR-0059): while voice mode talks to an agent (the voiced agent), a second
//! process of the voiced agent's harness, on that harness's voice model, with no tools, says aloud
//! what the voiced agent's conversation shows. It hears the person's message the moment it is sent,
//! each text block and tool call of the voiced agent's turn as it streams, and its final reply when
//! the turn ends, each as one turn of its own, and what it says streams to the connection holding the
//! `voice` lease as `voice_said`, never entering the voiced agent's transcript. Progress waits behind
//! what it is saying and gathers into one feed while it waits. A new message from the person
//! interrupts whatever it is still saying and drops everything waiting about older turns.
//! Dropping the [`VoiceAgent`] ends its task, which drops the process's handle and kills it.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use wheel_proto::{AgentEvent, ConfigKind, ServerMsg, StampedEvent, VoiceAgentInfo};

use crate::agent::Agent;
use crate::driver::{self, Conversation, DriverEvent, DriverHandle, Launch};
use crate::resume::Harness;

/// How long a voice agent's process may take to be ready before `agent_voice` gives up on it.
const READY_WITHIN: std::time::Duration = std::time::Duration::from_secs(60);

/// The voice agent's brief, which replaces its harness's own instructions.
pub(crate) const VOICE_BRIEF: &str = include_str!("voice-agent.md");

/// A running voice agent, speaking for one voiced agent to one connection.
pub(crate) struct VoiceAgent {
    pub harness: Harness,
    pub model: &'static str,
    pub pid: u32,
    task: JoinHandle<()>,
}

impl Drop for VoiceAgent {
    fn drop(&mut self) {
        self.task.abort();
        tracing::info!(pid = self.pid, "voice agent stopped");
    }
}

impl VoiceAgent {
    /// Start a voice agent for `voiced`, streaming what it says to `out`, once its process is up.
    /// Refused for a harness with no voice model, and when the process ends before it is ready
    /// (a harness that does not know the model ends so).
    pub(crate) async fn start(voiced: &Arc<Agent>, out: mpsc::Sender<ServerMsg>) -> Result<VoiceAgent, String> {
        let harness = voiced.harness();
        let model = driver::voice_model(harness).ok_or_else(|| format!("{} has no voice mode", harness.name()))?;
        // A folder of its own, so no project's files or instructions reach it.
        let cwd = std::env::temp_dir().join("wheel-voice-agent");
        std::fs::create_dir_all(&cwd).map_err(|e| format!("could not make {}: {e}", cwd.display()))?;
        // Heard from now, so what the person says while the process starts is spoken once it is up.
        let heard = voiced.subscribe();
        let mut handle = driver::launch(Launch {
            agent: harness,
            command: voiced.command().to_owned(),
            cwd,
            config_dir: voiced.home().map(Into::into),
            brief: Some(VOICE_BRIEF.to_owned()),
            // It is no pane, so it gets none of the `WHEEL_` variables that name one.
            env: voiced.env().iter().filter(|(k, _)| !k.starts_with("WHEEL_")).cloned().collect(),
            conversation: Conversation::New(crate::claude::new_conversation_id()),
            model: Some(model.to_owned()),
            permissions: Default::default(),
            voice: Default::default(),
            voice_agent: true,
            uploads: None,
        })?;
        let pid = handle._group.0;
        let options = tokio::time::timeout(READY_WITHIN, async {
            loop {
                match handle.events.recv().await {
                    Some(DriverEvent::Ready { options, .. }) => return Ok(options),
                    Some(DriverEvent::Exited { error }) => {
                        return Err(error.unwrap_or_else(|| "the voice agent's process ended as it started".into()))
                    }
                    Some(DriverEvent::Refused(error)) => return Err(error),
                    Some(_) => {}
                    None => return Err("the voice agent's process ended as it started".into()),
                }
            }
        })
        .await
        .map_err(|_| format!("the voice agent was not ready within {} s", READY_WITHIN.as_secs()))??;
        let offered = options.iter().find(|o| o.id == "model").and_then(|o| match &o.kind {
            ConfigKind::Select { choices, .. } => Some(choices.iter().any(|c| c.value == model)),
            _ => None,
        });
        if offered == Some(false) {
            tracing::warn!(agent = %voiced.name, model, "the voice agent's harness does not list its voice model");
        }
        tracing::info!(agent = %voiced.name, pid, model, "voice agent started");
        let task = tokio::spawn(run(voiced.name.clone(), heard, handle, out));
        Ok(VoiceAgent { harness, model, pid, task })
    }

    /// What `status` says of it; none once its process has ended.
    pub(crate) fn info(&self) -> Option<VoiceAgentInfo> {
        (!self.task.is_finished())
            .then(|| VoiceAgentInfo { harness: self.harness.name().to_owned(), model: self.model.to_owned(), pid: self.pid })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// What the person said to the voiced agent.
    Person,
    /// What the voiced agent wrote or ran partway through its turn.
    Progress,
    /// The voiced agent's final reply.
    Reply,
}

/// One turn's worth for the voice agent to speak about, for the voiced agent's turn `turn`, whose
/// message was sent at `since`.
#[derive(Debug)]
struct Feed {
    turn: u64,
    kind: Kind,
    text: String,
    since: Instant,
}

impl Feed {
    fn prompt(&self) -> String {
        match self.kind {
            Kind::Person => format!("The person said:\n{}", self.text),
            Kind::Progress => format!("Partway through its turn, the agent:\n{}", self.text),
            Kind::Reply => format!("The agent's reply:\n{}", self.text),
        }
    }

    /// Take a later progress feed of the same turn into this one, so a busy voice agent speaks once
    /// about everything that happened while it talked.
    fn absorb(&mut self, later: &Feed) -> bool {
        let same = self.kind == Kind::Progress && later.kind == Kind::Progress && self.turn == later.turn;
        if same {
            self.text = format!("{}\n{}", self.text, later.text);
        }
        same
    }
}

/// Put `feed` in line: a progress feed joins one already waiting for its turn, a reply drops the
/// progress still waiting for its turn, and anything about a turn older than `newest` (the person's
/// latest message) is stale and dropped. Returns whether it was kept.
fn enqueue(queue: &mut VecDeque<Feed>, feed: Feed, newest: u64) -> bool {
    if feed.kind != Kind::Person && feed.turn < newest {
        return false;
    }
    match feed.kind {
        Kind::Person => queue.clear(),
        Kind::Reply => queue.retain(|f| !(f.kind == Kind::Progress && f.turn == feed.turn)),
        Kind::Progress => {
            if queue.back_mut().is_some_and(|back| back.absorb(&feed)) {
                return true;
            }
        }
    }
    queue.push_back(feed);
    true
}

/// Reads the voiced agent's events into feeds: the person's message when it is sent, each text
/// block a tool call ends together with that call's title, and the reply's last text block (what
/// follows its last tool call) when the turn ends.
#[derive(Default)]
struct Listener {
    reply: String,
    /// The turn running now, which progress belongs to.
    turn: u64,
    sent: std::collections::HashMap<u64, Instant>,
}

impl Listener {
    fn hear(&mut self, event: &AgentEvent, now: Instant) -> Option<Feed> {
        match event {
            AgentEvent::User { turn, text } => {
                self.sent.insert(*turn, now);
                Some(Feed { turn: *turn, kind: Kind::Person, text: text.clone(), since: now })
            }
            AgentEvent::TurnStart { turn } => {
                self.turn = *turn;
                self.reply.clear();
                None
            }
            AgentEvent::ToolCall { title, .. } => {
                let block = std::mem::take(&mut self.reply);
                let text = [("wrote", block.trim()), ("ran", title.trim())]
                    .iter()
                    .filter(|(_, t)| !t.is_empty())
                    .map(|(what, t)| format!("{what}: {t}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let since = self.sent.get(&self.turn).copied().unwrap_or(now);
                (!text.is_empty()).then_some(Feed { turn: self.turn, kind: Kind::Progress, text, since })
            }
            AgentEvent::Text { text } => {
                self.reply.push_str(text);
                None
            }
            AgentEvent::TextRevised { streamed, text } => {
                if let Some(head) = self.reply.strip_suffix(streamed.as_str()) {
                    self.reply = format!("{head}{text}");
                }
                None
            }
            AgentEvent::TurnEnd { turn, stop_reason } => {
                let reply = std::mem::take(&mut self.reply);
                // A message steered into the running turn started last, and the reply answers it.
                // A turn already running when voice mode started was never seen to start.
                self.turn = self.turn.max(*turn);
                let since = self.sent.remove(&self.turn).unwrap_or(now);
                self.sent.remove(turn);
                (stop_reason != "cancelled" && !reply.trim().is_empty())
                    .then(|| Feed { turn: self.turn, kind: Kind::Reply, text: reply.trim().to_owned(), since })
            }
            _ => None,
        }
    }
}

/// The voice-agent turn running now.
struct Speaking {
    turn: u64,
    kind: Kind,
    since: Instant,
    fed: Instant,
    first: Option<Instant>,
    chars: usize,
    /// Blank text streamed before anything else, sent only once real text follows it.
    blank: String,
    /// A newer message made it stale: it was cancelled, and nothing more of it is sent.
    dropped: bool,
}

fn ms(since: Instant) -> u64 {
    since.elapsed().as_millis() as u64
}

async fn run(
    agent: String,
    mut heard: broadcast::Receiver<StampedEvent>,
    mut voice: DriverHandle,
    out: mpsc::Sender<ServerMsg>,
) {
    let mut listener = Listener::default();
    let mut queue: VecDeque<Feed> = VecDeque::new();
    let mut speaking: Option<Speaking> = None;
    // The turn of the person's latest message: feeds about older turns are stale.
    let mut newest = 0;
    loop {
        tokio::select! {
            event = heard.recv() => match event {
                Ok(stamped) => {
                    let Some(feed) = listener.hear(&stamped.event, Instant::now()) else { continue };
                    if feed.kind == Kind::Person {
                        // What is still to be said about the last message is stale now.
                        newest = feed.turn;
                        if let Some(s) = speaking.as_mut().filter(|s| !s.dropped) {
                            s.dropped = true;
                            let _ = voice.input.cancel();
                        }
                    }
                    let (turn, kind, chars) = (feed.turn, feed.kind, feed.text.len());
                    let kept = enqueue(&mut queue, feed, newest);
                    tracing::info!(%agent, turn, kind = ?kind, chars, kept, "voice feed");
                }
                Err(broadcast::error::RecvError::Lagged(missed)) => {
                    tracing::warn!(%agent, missed, "the voice agent fell behind the voiced agent");
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },
            event = voice.events.recv() => match event {
                Some(DriverEvent::Transcript(AgentEvent::Text { text })) => {
                    if let Some(s) = speaking.as_mut().filter(|s| !s.dropped) {
                        // A turn that says nothing but blank space sends nothing at all.
                        if s.first.is_none() && text.trim().is_empty() {
                            s.blank.push_str(&text);
                            continue;
                        }
                        s.first.get_or_insert_with(Instant::now);
                        let text = std::mem::take(&mut s.blank) + &text;
                        s.chars += text.len();
                        let said = ServerMsg::VoiceSaid { agent: agent.clone(), turn: s.turn, text, ms: ms(s.since), done: false };
                        let _ = out.send(said).await;
                    }
                }
                Some(end @ (DriverEvent::TurnEnd { .. } | DriverEvent::TurnFailed { .. } | DriverEvent::TurnDropped)) => {
                    if let Some(s) = speaking.take() {
                        let first_ms = s.first.map(|f| f.duration_since(s.fed).as_millis() as u64);
                        let failed = match end { DriverEvent::TurnFailed { message } => Some(message), _ => None };
                        tracing::info!(%agent, turn = s.turn, kind = ?s.kind, first_ms, total_ms = ms(s.fed), since_sent_ms = ms(s.since), chars = s.chars, dropped = s.dropped, failed, "voice turn");
                        // Nothing said, nothing sent: a feed with nothing new to tell is silent.
                        if !s.dropped && s.first.is_some() {
                            let _ = out.send(ServerMsg::VoiceSaid { agent: agent.clone(), turn: s.turn, text: String::new(), ms: ms(s.since), done: true }).await;
                        }
                    }
                }
                Some(DriverEvent::Exited { error }) => {
                    tracing::warn!(%agent, error = ?error, "the voice agent's process ended");
                    return;
                }
                Some(_) => {}
                None => return,
            },
        }
        if speaking.is_none() {
            if let Some(feed) = queue.pop_front() {
                if voice.input.prompt(feed.prompt()).is_err() {
                    return;
                }
                let now = Instant::now();
                speaking = Some(Speaking { turn: feed.turn, kind: feed.kind, since: feed.since, fed: now, first: None, chars: 0, blank: String::new(), dropped: false });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_listener_feeds_the_message_then_the_last_text_block_of_the_reply() {
        let mut l = Listener::default();
        let now = Instant::now();
        let mut fed = |e: AgentEvent| l.hear(&e, now).map(|f| (f.turn, f.kind, f.text));
        assert_eq!(fed(AgentEvent::User { turn: 3, text: "why did it fail".into() }), Some((3, Kind::Person, "why did it fail".into())));
        assert_eq!(fed(AgentEvent::TurnStart { turn: 3 }), None);
        fed(AgentEvent::Text { text: "Let me look.".into() });
        let call = |title: &str| AgentEvent::ToolCall { id: "c".into(), title: title.into(), tool_kind: "read".into(), status: "pending".into(), content: vec![], detail: None };
        assert_eq!(fed(call("Read")), Some((3, Kind::Progress, "wrote: Let me look.\nran: Read".into())), "a tool call ends the block before it");
        assert_eq!(fed(call("Grep")), Some((3, Kind::Progress, "ran: Grep".into())), "a call with no text before it is its title alone");
        fed(AgentEvent::Text { text: "The test ".into() });
        fed(AgentEvent::Text { text: "timed out.".into() });
        fed(AgentEvent::TextRevised { streamed: "timed out.".into(), text: "timed out at 30 s.".into() });
        assert_eq!(fed(AgentEvent::TurnEnd { turn: 3, stop_reason: "end_turn".into() }), Some((3, Kind::Reply, "The test timed out at 30 s.".into())));
        fed(AgentEvent::Text { text: "half".into() });
        assert_eq!(fed(AgentEvent::TurnEnd { turn: 4, stop_reason: "cancelled".into() }), None, "a cancelled turn's text is no reply");
        fed(AgentEvent::Text { text: "already running".into() });
        assert_eq!(fed(AgentEvent::TurnEnd { turn: 7, stop_reason: "end_turn".into() }), Some((7, Kind::Reply, "already running".into())), "a turn never seen to start keeps its own number");
    }

    #[test]
    fn waiting_progress_gathers_and_gives_way_to_the_reply_and_to_a_newer_message() {
        let now = Instant::now();
        let feed = |turn, kind, text: &str| Feed { turn, kind, text: text.into(), since: now };
        let shown = |q: &VecDeque<Feed>| q.iter().map(|f| (f.turn, f.kind, f.text.clone())).collect::<Vec<_>>();
        let mut q = VecDeque::new();
        assert!(enqueue(&mut q, feed(2, Kind::Person, "go"), 2));
        assert!(enqueue(&mut q, feed(2, Kind::Progress, "ran: Read"), 2));
        assert!(enqueue(&mut q, feed(2, Kind::Progress, "ran: Grep"), 2));
        assert_eq!(shown(&q), [(2, Kind::Person, "go".into()), (2, Kind::Progress, "ran: Read\nran: Grep".into())], "two waiting progress feeds are one");
        assert!(enqueue(&mut q, feed(2, Kind::Reply, "done"), 2));
        assert_eq!(shown(&q), [(2, Kind::Person, "go".into()), (2, Kind::Reply, "done".into())], "the reply drops the progress before it");
        assert!(enqueue(&mut q, feed(3, Kind::Person, "next"), 3));
        assert_eq!(shown(&q), [(3, Kind::Person, "next".into())], "a new message drops what waited");
        assert!(!enqueue(&mut q, feed(2, Kind::Progress, "ran: Edit"), 3), "an older turn's progress is stale");
        assert!(!enqueue(&mut q, feed(2, Kind::Reply, "late"), 3), "an older turn's reply is stale");
        assert_eq!(q.len(), 1);
    }
}
