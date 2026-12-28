//! An agent pane's conversation as the daemon streams it: `agent_attached` carries the
//! transcript so far, then `agent` events follow, text arriving in chunks.
//!
//! The fold mirrors WheelKit's `Transcript` (`apple/WheelKit/Sources/WheelKit/Transcript.swift`):
//! a message the person sends sits at the bottom as queued until its `turn_start` moves it into
//! place, the turn's rows follow it, a retract takes a message back, tool calls update in place
//! by id, the one plan row is replaced whole, and a turn's end or an error closes everything open.
use std::collections::HashMap;
use wheel_proto::{AgentEvent, AgentFooter, CardRef, ConfigOption, ContextUse, PlanItem, ServerMsg, StampedEvent, ToolContent};

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// A message the person sent; `queued` while it waits for its turn to start.
    User { text: String, queued: bool },
    /// A reload of the pane's agent waiting in its queue (`reload`): `text` says what it sets. It
    /// leaves the queue by a `retract`, never by a turn starting.
    Reload { text: String },
    /// The agent's reply text; streamed chunks are merged into one row.
    Reply(String),
    /// The agent's reasoning; streamed chunks are merged into one row.
    Thought(String),
    /// A tool call; later updates change its title, status and content in place. `detail` is what
    /// the call ran on when `title` is the agent's own description of it.
    Tool { id: String, title: String, kind: String, status: String, content: Vec<ToolContent>, detail: Option<String> },
    Plan(Vec<PlanItem>),
    /// The agent switched its own mode and has no `mode` option to show it in.
    Mode(String),
    /// A pane or an artifact the agent put in its transcript (`wheel agent card`), drawn live.
    Card(CardRef),
    /// A turn that stopped for a reason other than finishing.
    Notice(String),
    Error(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: usize,
    pub kind: Kind,
    /// The turn a `User` row's message was queued as; none for every other kind.
    pub turn: Option<u64>,
    /// A tool call or a thought still in progress: no final status yet and its turn has not ended.
    pub open: bool,
    /// When the row's first event arrived, in seconds since 1970 on this client's clock; none for
    /// replayed history.
    pub started: Option<f64>,
    /// On a `User` row: when its turn started, which a queued message waits for; none for replayed history.
    pub began: Option<f64>,
    /// When a tool call or thought ended; none while it runs and for replayed history.
    pub ended: Option<f64>,
    /// On a `User` row: its turn ended, when (none for replayed history), and the person stopped it.
    pub turn_done: bool,
    pub turn_ended: Option<f64>,
    pub turn_stopped: bool,
}

impl Row {
    pub(crate) fn new(id: usize, kind: Kind, turn: Option<u64>, started: Option<f64>) -> Row {
        Row { id, kind, turn, open: false, started, began: None, ended: None, turn_done: false, turn_ended: None, turn_stopped: false }
    }

    /// The row as the shared chat library lays it out.
    pub fn chat_row(&self) -> wheel_chat::ChatRow {
        use wheel_chat::RowKind;
        let kind = match &self.kind {
            Kind::User { queued, .. } => RowKind::User { queued: *queued },
            Kind::Reload { .. } => RowKind::User { queued: true },
            Kind::Reply(_) => RowKind::Agent,
            Kind::Thought(_) => RowKind::Thought,
            Kind::Tool { title, kind, status, content, detail, .. } => RowKind::Tool {
                title: title.clone(),
                kind: kind.clone(),
                status: status.clone(),
                content: content.iter().map(tool_part).collect(),
                detail: detail.clone(),
            },
            Kind::Plan(_) => RowKind::Plan,
            Kind::Mode(_) => RowKind::Mode,
            Kind::Card(_) => RowKind::Card,
            Kind::Notice(_) => RowKind::Notice,
            Kind::Error(_) => RowKind::Error,
        };
        wheel_chat::ChatRow {
            id: self.id as i64,
            kind,
            started: self.started,
            ended: self.ended,
            open: self.open,
            turn_done: self.turn_done,
            turn_ended: self.turn_ended,
            turn_stopped: self.turn_stopped,
        }
    }
}

fn tool_part(content: &ToolContent) -> wheel_chat::ToolPart {
    match content {
        ToolContent::Text { text } => wheel_chat::ToolPart::Text { text: text.clone() },
        ToolContent::Diff { path, old_text, new_text } => wheel_chat::ToolPart::Diff { path: path.clone(), old_text: old_text.clone(), new_text: new_text.clone() },
        ToolContent::Unknown => wheel_chat::ToolPart::Other,
    }
}

/// Seconds since the Unix epoch, as a transcript's clock reads them.
pub fn now_secs() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0., |d| d.as_secs_f64())
}

/// Statuses after which a tool call does no more work.
fn is_final(status: &str) -> bool {
    matches!(status, "completed" | "failed")
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transcript {
    pub rows: Vec<Row>,
    /// Kept from before a restart, and not yet answered for by an attach on the new connection.
    held: bool,
    /// The kept rows await the resumed conversation's own attach.
    stale: bool,
    /// The agent left `starting` while they still did, and no new attach has been sent for it.
    reattach: bool,
    /// The agent's state as its wire phase (`starting`, `ready`, `busy`, `failed`, `switching`,
    /// `gave_up`).
    pub state: String,
    /// How full the context window is, as the agent last reported it; none until it has.
    pub context: Option<ContextUse>,
    /// What the status line shows besides the context and controls; none until the daemon said.
    pub footer: Option<AgentFooter>,
    /// The controls the agent offers, in draw order (`footer::sorted_config`).
    pub config: Vec<ConfigOption>,
    /// The commands the agent's session says it accepts (`agent_commands`); none until it has.
    pub commands: Option<Vec<String>>,
    next_id: usize,
    tool_rows: HashMap<String, usize>,
    plan_row: Option<usize>,
    /// The turns of the queued rows at the end of `rows`, in the same order.
    queued_turns: Vec<u64>,
    /// The turn that has started and produced nothing yet, so its message can still be taken back.
    unanswered_turn: Option<u64>,
    /// The first row whose content or place changed since the view last took it, so the view
    /// lays out again only the rows from there on.
    changed: Option<usize>,
    /// The rows were replaced whole (an attach) since the view last took it.
    replaced: bool,
    /// How many times an attach replaced the rows.
    pub attaches: u64,
    /// Counts the tool calls and updates taken, so `tools_done` is walked only after one.
    pub tool_events: u64,
    /// This client's clock minus the daemon's, in seconds, as of the last attach: event stamps are
    /// on the daemon's clock.
    pub(crate) clock_offset: f64,
}

/// What a right-click on a message offers (WheelUI's `MessageMenu.swift`): its two copies, then,
/// after a separator, attaching it to the next send. The same three on the person's messages and
/// the agent's replies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageAction {
    CopyPlain,
    CopyMarkdown,
    Attach,
}

impl MessageAction {
    pub const ALL: [MessageAction; 3] = [MessageAction::CopyPlain, MessageAction::CopyMarkdown, MessageAction::Attach];
    pub fn id(self) -> &'static str {
        match self {
            MessageAction::CopyPlain => "copy",
            MessageAction::CopyMarkdown => "markdown",
            MessageAction::Attach => "attach",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            MessageAction::CopyPlain => "Copy message",
            MessageAction::CopyMarkdown => "Copy message as Markdown",
            MessageAction::Attach => "Attach message as context",
        }
    }
    /// A separator sits before this item.
    pub fn separated_above(self) -> bool {
        self == MessageAction::Attach
    }
    /// The menu's lines as `lastMessageMenu` holds them: each title, "-" for a separator.
    pub fn lines() -> Vec<&'static str> {
        MessageAction::ALL.iter().flat_map(|a| a.separated_above().then_some("-").into_iter().chain([a.title()])).collect()
    }
}

impl Transcript {
    /// Each finished tool call's id and the text it names files in (title, what it ran on, its
    /// text output and the paths it changed): what may have made or removed a file, so the files
    /// these texts name are asked about again. The text is built only when called, as every
    /// finished call is walked again after each tool event and nearly all have been taken before.
    pub fn tools_done(&self) -> impl Iterator<Item = (&str, impl FnOnce() -> String + '_)> + '_ {
        self.rows.iter().filter_map(|r| match &r.kind {
            Kind::Tool { id, title, status, content, detail, .. } if is_final(status) => {
                let text = move || {
                    let mut text = vec![title.as_str()];
                    text.extend(detail.as_deref());
                    text.extend(content.iter().filter_map(|c| match c {
                        ToolContent::Text { text } => Some(text.as_str()),
                        ToolContent::Diff { path, .. } => Some(path.as_str()),
                        _ => None,
                    }));
                    text.join("\n")
                };
                Some((id.as_str(), text))
            }
            _ => None,
        })
    }
    /// Row `ix`'s Markdown source when it is a message (`messageTexts`): the person's message as
    /// typed, or the agent's reply. None for every other row, which opens no message menu.
    pub fn message_markdown(&self, ix: usize) -> Option<&str> {
        match &self.rows.get(ix)?.kind {
            Kind::User { text, .. } | Kind::Reply(text) => Some(text),
            _ => None,
        }
    }
    /// Take one server message. Returns whether it was about `agent`.
    pub fn on_message(&mut self, message: &ServerMsg, agent: &str) -> bool {
        match message {
            ServerMsg::AgentAttached { agent: a, state, events, config, context, now, .. } if a == agent => {
                self.clock_offset = now_secs() - *now as f64 / 1000.;
                // A resuming agent answers before it has read its conversation: keep what is
                // drawn until wheeld sends it again.
                if std::mem::take(&mut self.held) && events.is_empty() && state.phase() == "starting" {
                    self.state = state.phase().to_owned();
                    self.attaches += 1;
                    self.stale = true;
                    return true;
                }
                (self.stale, self.reattach) = (false, false);
                self.context = *context;
                self.config = crate::footer::sorted_config(config);
                self.forget_rows();
                self.attaches += 1;
                self.state = state.phase().to_owned();
                for event in events {
                    self.stamped(event);
                }
                crate::applog::info(crate::applog::area::CHAT, &format!(
                    "transcript {agent}: replaced by an attach, {} events in, {} rows drawn from them, state={} context={} attach={}",
                    events.len(), self.rows.len(), self.state, self.context.map_or("none".to_owned(), |c| format!("{}%", c.percent())), self.attaches));
                true
            }
            ServerMsg::Agent { agent: a, event } if a == agent => {
                self.stamped(event);
                true
            }
            ServerMsg::AgentStateChanged { agent: a, state } if a == agent => {
                self.state = state.phase().to_owned();
                // The state and the resent conversation come on separate streams, in either order,
                // and a conversation that did not reopen is not resent: only an attach says.
                self.reattach = self.stale && self.state != "starting";
                true
            }
            ServerMsg::AgentContext { agent: a, context } if a == agent => {
                self.context = *context;
                true
            }
            ServerMsg::AgentFooter { agent: a, footer } if a == agent => {
                self.footer = Some(footer.clone());
                true
            }
            ServerMsg::AgentConfig { agent: a, options } if a == agent => {
                self.config = crate::footer::sorted_config(options);
                true
            }
            ServerMsg::AgentCommands { agent: a, commands } if a == agent => {
                self.commands = Some(commands.clone());
                true
            }
            _ => false,
        }
    }

    fn forget_rows(&mut self) {
        self.rows.clear();
        self.touch(0);
        self.replaced = true;
        self.tool_rows.clear();
        self.plan_row = None;
        self.queued_turns.clear();
        self.unanswered_turn = None;
    }

    /// The server running the agent is gone: no turn runs or waits.
    pub fn interrupted(&mut self) {
        self.state = "ready".into();
        self.queued_turns.clear();
        self.unanswered_turn = None;
    }

    /// The server is restarting and this transcript stays on screen until the new one attaches.
    pub fn hold(&mut self) {
        self.held = true;
    }

    /// Whether to attach again, said once.
    pub fn take_reattach(&mut self) -> bool {
        std::mem::take(&mut self.reattach)
    }

    /// Holds its agent's conversation as this connection has it.
    pub fn current(&self) -> bool {
        !self.held && !self.stale && self.attaches > 0 && self.state != "starting"
    }

    pub fn busy(&self) -> bool {
        self.state == "busy"
    }

    /// The turns of the messages waiting behind the running turn, in the order they will run.
    pub fn queued_turns(&self) -> &[u64] {
        &self.queued_turns
    }

    /// The turn that started and has said nothing yet, so its message can still be taken back.
    pub fn unanswered_turn(&self) -> Option<u64> {
        self.unanswered_turn
    }

    /// The text of the person's message sent as `turn`.
    /// The turn of the reload waiting in the queue, if one is.
    pub fn queued_reload(&self) -> Option<u64> {
        self.rows.iter().rev().filter(|r| matches!(r.kind, Kind::Reload { .. })).find_map(|r| r.turn.filter(|t| self.queued_turns.contains(t)))
    }

    pub fn user_text(&self, turn: u64) -> Option<&str> {
        self.rows.iter().rev().find(|r| r.turn == Some(turn)).and_then(|r| match &r.kind {
            Kind::User { text, .. } => Some(text.as_str()),
            _ => None,
        })
    }

    /// The message of the latest turn begun: its turn and text. wheeld retracts it when a stop
    /// lands before the agent takes it in.
    pub fn last_started_message(&self) -> Option<(u64, &str)> {
        self.rows[..self.settled()].iter().rev().find_map(|r| match &r.kind {
            Kind::User { text, .. } => Some((r.turn?, text.as_str())),
            _ => None,
        })
    }

    /// How many turns the conversation holds through row `ix`: the prompts at or before it, a turn
    /// being one prompt and what the agent did after it, as wheeld counts (`ChatFork.swift`'s
    /// `turnCount`). None for a row before any prompt.
    pub fn turn_count(&self, ix: usize) -> Option<u32> {
        let through = self.rows.get(..=ix)?;
        let turns = through.iter().filter(|r| matches!(r.kind, Kind::User { .. })).count() as u32;
        (turns > 0).then_some(turns)
    }

    /// The turn count to fork at for row `ix`, or None when it cannot be forked from: the harness
    /// or wheeld cannot (`can_fork` false), or its turn is the one running (`forkTurns`). A
    /// message queued behind the running turn is no turn yet, so it leaves that turn running.
    pub fn fork_turns(&self, ix: usize, can_fork: bool) -> Option<u32> {
        let turns = self.turn_count(ix).filter(|_| can_fork)?;
        let total = self.rows.iter().filter(|r| matches!(r.kind, Kind::User { queued: false, .. })).count() as u32;
        (!(self.busy() && turns >= total)).then_some(turns)
    }

    /// The turn count to rewind to at row `ix`, or None when the agent cannot: the harness or
    /// wheeld cannot (`can` false), a turn runs or a message waits, or `ix` is already the end of
    /// the conversation, where a rewind would change nothing.
    pub fn rewind_turns(&self, ix: usize, can: bool) -> Option<u32> {
        let turns = self.turn_count(ix).filter(|_| can && !self.busy() && self.queued_turns.is_empty())?;
        let total = self.rows.iter().filter(|r| matches!(r.kind, Kind::User { .. })).count() as u32;
        (turns < total).then_some(turns)
    }

    /// Whether row `ix` is the last reply of a finished turn, which keeps a line for its buttons
    /// under it; an earlier reply shows them over its corner while the pointer is on it
    /// (`TranscriptView.swift`'s `lastRepliesOfFinishedTurns`). A queued message ends no turn.
    pub fn ends_turn(&self, ix: usize) -> bool {
        if !matches!(self.rows.get(ix).map(|r| &r.kind), Some(Kind::Reply(_))) {
            return false;
        }
        for row in &self.rows[ix + 1..] {
            match row.kind {
                Kind::Reply(_) => return false,
                Kind::User { queued: false, .. } => return true,
                _ => {}
            }
        }
        !self.busy()
    }

    /// The replies that draw their buttons (copy, play, fork) on a line of their own under them:
    /// the ends of finished turns, in row order (`ends_turn` for every row, in one pass from the
    /// end), whatever the harness can fork (`lastRepliesOfFinishedTurns`).
    pub fn turn_ends(&self) -> Vec<usize> {
        let (mut ends, mut finished, mut found) = (vec![], !self.busy(), false);
        for (ix, row) in self.rows.iter().enumerate().rev() {
            match row.kind {
                Kind::User { queued: false, .. } => (finished, found) = (true, false),
                Kind::Reply(_) if finished && !found => {
                    ends.push(ix);
                    found = true;
                }
                _ => {}
            }
        }
        ends.reverse();
        ends
    }

    /// What voice mode speaks when a turn ends (WheelKit's `lastReply`): every reply after the
    /// last sent message, joined. None when that turn wrote no reply.
    pub fn last_reply(&self) -> Option<String> {
        let start = self.rows.iter().rposition(|r| matches!(r.kind, Kind::User { queued: false, .. })).map_or(0, |i| i + 1);
        let replies: Vec<&str> = self.rows[start..].iter().filter_map(|r| match &r.kind { Kind::Reply(t) => Some(t.as_str()), _ => None }).collect();
        (!replies.is_empty()).then(|| replies.join("\n\n"))
    }

    /// Rows above the queued messages.
    fn settled(&self) -> usize {
        self.rows.len() - self.queued_turns.len()
    }

    fn last_settled(&self) -> Option<usize> {
        self.settled().checked_sub(1)
    }

    fn append(&mut self, kind: Kind, started: Option<f64>) -> usize {
        let at = self.settled();
        self.rows.insert(at, Row::new(self.next_id, kind, None, started));
        self.next_id += 1;
        self.touch(at);
        at
    }

    /// Note that row `at` and every row after it may have changed.
    fn touch(&mut self, at: usize) {
        self.changed = Some(self.changed.map_or(at, |c| c.min(at)));
    }

    /// The first row that changed since the last call, if any; the next call starts afresh.
    pub fn take_changed(&mut self) -> Option<usize> {
        self.changed.take()
    }

    /// Whether the rows were replaced whole since the last call; the next call starts afresh.
    pub fn take_replaced(&mut self) -> bool {
        std::mem::take(&mut self.replaced)
    }

    fn close_all(&mut self, at: Option<f64>) {
        for i in 0..self.rows.len() {
            self.close(i, at);
        }
    }

    /// Take an event that carries no time (replayed history, a past conversation).
    pub fn event(&mut self, event: &AgentEvent) {
        self.event_at(event, None);
    }

    /// Take an event the daemon stamped `stamp` milliseconds since 1970 on its clock.
    pub fn stamped(&mut self, event: &StampedEvent) {
        let at = event.at.map(|ms| ms as f64 / 1000. + self.clock_offset);
        self.event_at(&event.event, at);
    }

    /// End row `i`: it stops running and, when it started with a time, ends at `at`.
    fn close(&mut self, i: usize, at: Option<f64>) {
        let row = &mut self.rows[i];
        if row.open {
            row.open = false;
            if row.started.is_some() {
                row.ended = at;
            }
            self.touch(i);
        }
    }

    /// Mark the turn in progress as ended: its message is the last settled one that has not ended.
    fn finish_turn(&mut self, at: Option<f64>, stopped: bool) {
        let settled = self.settled();
        if let Some(i) = self.rows[..settled].iter().rposition(|r| matches!(r.kind, Kind::User { .. }))
            && !self.rows[i].turn_done
        {
            let row = &mut self.rows[i];
            (row.turn_done, row.turn_ended, row.turn_stopped) = (true, at, stopped);
            self.touch(i);
        }
    }

    /// The rows as the shared chat library lays them out.
    pub fn chat_rows(&self) -> Vec<wheel_chat::ChatRow> {
        self.rows.iter().map(Row::chat_row).collect()
    }

    fn event_at(&mut self, event: &AgentEvent, at: Option<f64>) {
        // A thought ends when its turn moves on to something else: a reply, a tool call, a plan,
        // or the turn's end. An update to an earlier call, or a later message being queued, is not
        // the turn moving on.
        if matches!(event, AgentEvent::Text { .. } | AgentEvent::ToolCall { .. } | AgentEvent::Plan { .. } | AgentEvent::Mode { .. } | AgentEvent::Card { .. } | AgentEvent::TurnEnd { .. } | AgentEvent::Error { .. })
            && let Some(last) = self.last_settled()
            && matches!(self.rows[last].kind, Kind::Thought(_))
        {
            self.close(last, at);
        }
        // Only an event that answers the turn clears it; one this build cannot read answers nothing.
        if !matches!(event, AgentEvent::User { .. } | AgentEvent::Reload { .. } | AgentEvent::TurnStart { .. } | AgentEvent::Retract { .. } | AgentEvent::TextRevised { .. } | AgentEvent::ThoughtRevised { .. } | AgentEvent::Unknown(_)) {
            self.unanswered_turn = None;
        }
        match event {
            AgentEvent::User { turn, text } => {
                self.touch(self.rows.len());
                self.rows.push(Row::new(self.next_id, Kind::User { text: without_inbox(text), queued: true }, Some(*turn), at));
                self.next_id += 1;
                self.queued_turns.push(*turn);
            }
            AgentEvent::Reload { turn, text } => {
                self.touch(self.rows.len());
                self.rows.push(Row::new(self.next_id, Kind::Reload { text: text.clone() }, Some(*turn), at));
                self.next_id += 1;
                self.queued_turns.push(*turn);
            }
            AgentEvent::TurnStart { turn } => {
                let Some(position) = self.queued_turns.iter().position(|t| t == turn) else { return };
                let settled = self.settled();
                let mut row = self.rows.remove(settled + position);
                self.queued_turns.remove(position);
                if let Kind::User { queued, .. } = &mut row.kind {
                    *queued = false;
                    row.began = at;
                }
                self.rows.insert(settled, row);
                self.touch(settled);
                self.unanswered_turn = Some(*turn);
            }
            AgentEvent::Retract { turn } => {
                if let Some(position) = self.queued_turns.iter().position(|t| t == turn) {
                    let settled = self.settled();
                    self.rows.remove(settled + position);
                    self.touch(settled + position);
                    self.queued_turns.remove(position);
                } else {
                    // wheeld may drop a running message after later events of its turn.
                    let settled = self.settled();
                    if let Some(index) = self.rows[..settled].iter().rposition(|r| r.turn == Some(*turn) && matches!(r.kind, Kind::User { .. })) {
                        self.rows.remove(index);
                        self.touch(index);
                    }
                }
                if self.unanswered_turn == Some(*turn) {
                    self.unanswered_turn = None;
                }
            }
            AgentEvent::Text { text } => match self.last_settled().map(|i| (i, &mut self.rows[i].kind)) {
                Some((i, Kind::Reply(t))) => {
                    t.push_str(text);
                    self.touch(i);
                }
                _ => {
                    self.append(Kind::Reply(text.clone()), at);
                }
            },
            AgentEvent::Thought { text } => match self.last_settled().map(|i| (i, &mut self.rows[i])) {
                Some((i, Row { kind: Kind::Thought(t), open: true, .. })) => {
                    t.push_str(text);
                    self.touch(i);
                }
                _ => {
                    let row = self.append(Kind::Thought(text.clone()), at);
                    self.rows[row].open = true;
                }
            },
            AgentEvent::TextRevised { streamed, text } => {
                if let Some((i, Kind::Reply(t))) = self.last_settled().map(|i| (i, &mut self.rows[i].kind))
                    && let Some(kept) = replacing_end(t, streamed, text)
                {
                    *t = kept;
                    self.touch(i);
                }
            }
            AgentEvent::ThoughtRevised { streamed, text } => {
                if let Some((i, Kind::Thought(t))) = self.last_settled().map(|i| (i, &mut self.rows[i].kind))
                    && let Some(kept) = replacing_end(t, streamed, text)
                {
                    *t = kept;
                    self.touch(i);
                }
            }
            AgentEvent::ToolCall { id, title, tool_kind, status, content, detail } => {
                self.tool_events += 1;
                // A second call with the same id takes over the id; the earlier row gets no more updates.
                if let Some(&earlier) = self.tool_rows.get(id) {
                    self.close(earlier, at);
                }
                let row = self.append(Kind::Tool { id: id.clone(), title: title.clone(), kind: tool_kind.clone(), status: status.clone(), content: content.clone(), detail: detail.clone() }, at);
                if is_final(status) {
                    self.rows[row].ended = at;
                } else {
                    self.rows[row].open = true;
                }
                self.tool_rows.insert(id.clone(), row);
            }
            AgentEvent::ToolUpdate { id, title: new_title, status: new_status, content: new_content, .. } => {
                let Some(&row) = self.tool_rows.get(id) else { return };
                self.tool_events += 1;
                let Row { kind: Kind::Tool { title, status, content, .. }, .. } = &mut self.rows[row] else { return };
                if let Some(t) = new_title {
                    *title = t.clone();
                }
                let finished = new_status.as_ref().is_some_and(|s| is_final(s));
                if let Some(s) = new_status {
                    *status = s.clone();
                }
                if let Some(c) = new_content {
                    *content = c.clone();
                }
                if finished {
                    self.close(row, at);
                }
                self.touch(row);
            }
            AgentEvent::Plan { entries } => match self.plan_row {
                Some(at) => {
                    self.rows[at].kind = Kind::Plan(entries.clone());
                    self.touch(at);
                }
                None => self.plan_row = Some(self.append(Kind::Plan(entries.clone()), at)),
            },
            AgentEvent::Mode { mode } => {
                self.append(Kind::Mode(mode.clone()), at);
            }
            AgentEvent::Card { card } => {
                self.append(Kind::Card(card.clone()), at);
            }
            AgentEvent::TurnEnd { stop_reason, .. } => {
                self.close_all(at);
                self.finish_turn(at, stop_reason == "cancelled");
                if let Some(words) = stop_reason_words(stop_reason) {
                    self.append(Kind::Notice(format!("Turn ended: {words}")), at);
                }
            }
            AgentEvent::Error { message, .. } => {
                // A failed turn, or an agent that stopped: nothing it started is still running.
                self.close_all(at);
                self.finish_turn(at, false);
                self.append(Kind::Error(message.clone()), at);
            }
            // A kind a newer wheeld added: nothing here draws it (WheelKit's `AgentEvent.other`).
            AgentEvent::Unknown(_) => {}
        }
    }
}

/// `text` with its trailing `end` swapped for `replacement`; none when `text` does not end with `end`.
fn replacing_end(text: &str, end: &str, replacement: &str) -> Option<String> {
    let kept = text.strip_suffix(end)?;
    Some(format!("{kept}{replacement}"))
}

/// The words for an agent's stop reason, or none for a normal end, which needs no words
/// (WheelKit's `StopReason.words`).
pub fn stop_reason_words(reason: &str) -> Option<String> {
    Some(match reason {
        "end_turn" => return None,
        "max_tokens" => "Stopped at its length limit".to_owned(),
        "max_turn_requests" => "Stopped at its request limit".to_owned(),
        "refusal" => "Declined to continue".to_owned(),
        "cancelled" => "Cancelled".to_owned(),
        other => other
            .split('_')
            .map(|w| {
                let mut c = w.chars();
                c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" "),
    })
}

/// What a tool row shows: a glyph for the kind of action, a sentence,
/// the lines its diffs added and removed, and for a failed call the reason.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolRow {
    pub glyph: &'static str,
    pub label: String,
    pub added: Option<usize>,
    pub removed: Option<usize>,
    pub reason: Option<String>,
}

impl ToolRow {
    /// The words and counts come from the shared chat library; the glyph is this client's own mark.
    pub fn new(title: &str, kind: &str, status: &str, content: &[ToolContent], detail: Option<&str>) -> Self {
        let creates = content.iter().find_map(|c| match c {
            ToolContent::Diff { old_text, .. } => Some(old_text.is_none()),
            _ => None,
        }).unwrap_or(false);
        let words = wheel_chat::words::tool_row_words(title.replace(['\r', '\n'], " "), kind.to_owned(), status.to_owned(), content.iter().map(tool_part).collect(), detail.map(str::to_owned));
        Self {
            glyph: glyph(kind, creates),
            label: words.label,
            added: words.counts.map(|c| c.added as usize),
            removed: words.counts.map(|c| c.removed as usize),
            reason: words.reason,
        }
    }

    /// The paths of the row's diffs, in order, each once.
    pub fn diff_paths(content: &[ToolContent]) -> Vec<String> {
        let mut paths: Vec<String> = vec![];
        for c in content {
            if let ToolContent::Diff { path, .. } = c
                && !paths.contains(path)
            {
                paths.push(path.clone());
            }
        }
        paths
    }
}

/// What a request asks to do, in words, from the tool kind (WheelUI's `action`).
pub fn action(kind: &str) -> &'static str {
    match kind {
        "read" => "Read a file",
        "edit" => "Change a file",
        "delete" => "Delete a file",
        "move" => "Move a file",
        "search" => "Search",
        "execute" => "Run a command",
        "fetch" => "Fetch from the web",
        "think" => "Think",
        _ => "Use a tool",
    }
}

/// A short text mark per kind of action; GPUI has no SF Symbols.
fn glyph(kind: &str, creates: bool) -> &'static str {
    match kind {
        "read" => "▤",
        "search" => "⌕",
        "edit" if creates => "✚",
        "edit" => "✎",
        "delete" => "✕",
        "move" => "⇒",
        "execute" => "›_",
        "skill" => "✦",
        "subagent" => "⚇",
        "fetch" => "⊕",
        "mcp" => "⧉",
        "think" => "◌",
        _ => "⚒",
    }
}

/// The person's words with the `<wheel-inbox>` block wheeld attaches for an orchestrator taken out
/// (`daemon/src/inbox.rs`): its events show in Tasks, never in the chat.
fn without_inbox(text: &str) -> String {
    let Some(open) = text.find("<wheel-inbox") else { return text.to_string() };
    let Some(close) = text[open..].find("</wheel-inbox>").map(|at| open + at + "</wheel-inbox>".len()) else { return text.to_string() };
    format!("{}{}", &text[..open], &text[close..]).trim().to_string()
}

/// `chat.font.size`'s default (`daemon/src/settings.rs`).
pub const CHAT_FONT_SIZE: f32 = 14.;
/// The transcript's body text in rems (`text_sm`).
const BODY_REMS: f32 = 0.875;

/// `chat.font.size` in points, or none when it is not a size wheeld accepts (10 to 22).
pub fn chat_font_size(value: &str) -> Option<f32> {
    value.trim().parse::<f32>().ok().filter(|s| (10. ..=22.).contains(s))
}

/// How the transcript's text is set: `chat.font.size`, `chat.line_height`,
/// `chat.paragraph_spacing`, `chat.font.family`, `chat.bold.*`, `chat.text.color` and `chat.images.*`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChatType {
    pub size: f32,
    pub line_height: f64,
    pub paragraph_spacing: f64,
    /// The face by the name the Mac loads it under.
    pub family: &'static str,
    /// The weight of bold, headings and table headers.
    pub bold_weight: f32,
    /// Bold in the accent colour rather than the strongest text colour.
    pub accent_bold: bool,
    /// Body text as strong as the bold rather than muted.
    pub strong_text: bool,
    /// A reply's images are drawn rather than linked.
    pub images_inline: bool,
    /// The tallest a reply's image is drawn, in points.
    pub image_max_height: f32,
    /// The widest the conversation is, in points (`chat.limit_width`); none is the whole pane.
    pub max_width: Option<f32>,
    /// A long line of code wraps until its block's button says otherwise.
    pub code_wrap: bool,
    /// Bold's colour inside a coloured box, over the setting's.
    pub bold_tint: Option<u32>,
}

impl Default for ChatType {
    fn default() -> Self {
        ChatType { size: CHAT_FONT_SIZE, line_height: wheel_chat::METRICS.line_height, paragraph_spacing: wheel_chat::METRICS.paragraph_spacing, family: ".SystemUIFont", bold_weight: 700., accent_bold: false, strong_text: false, images_inline: true, image_max_height: wheel_chat::METRICS.image_max_height as f32, max_width: None, code_wrap: false, bold_tint: None }
    }
}

impl ChatType {
    /// Take one setting's value; false when `key` is not one of these or the value is not one wheeld accepts.
    pub fn apply(&mut self, key: &str, value: &str) -> bool {
        let number = |low: f64, high: f64| value.trim().parse::<f64>().ok().filter(|v| (low..=high).contains(v));
        match key {
            "chat.font.size" => chat_font_size(value).map(|v| self.size = v),
            "chat.line_height" => number(1.1, 2.0).map(|v| self.line_height = v),
            "chat.paragraph_spacing" => number(0., 24.).map(|v| self.paragraph_spacing = v),
            "chat.font.family" => font_family(value).map(|v| self.family = v),
            "chat.bold.weight" => match value {
                "600" => Some(600.),
                "700" => Some(700.),
                _ => None,
            }
            .map(|v| self.bold_weight = v),
            "chat.bold.color" => ["strong", "accent"].contains(&value).then(|| self.accent_bold = value == "accent"),
            "chat.text.color" => ["muted", "strong"].contains(&value).then(|| self.strong_text = value == "strong"),
            "chat.images.inline" => ["true", "false"].contains(&value).then(|| self.images_inline = value == "true"),
            "chat.images.max_height" => number(60., 600.).map(|v| self.image_max_height = v as f32),
            "chat.limit_width" => ["true", "false"].contains(&value).then(|| self.max_width = (value == "true").then_some(wheel_chat::METRICS.max_width as f32)),
            "code.wrap" => ["scroll", "wrap"].contains(&value).then(|| self.code_wrap = value == "wrap"),
            _ => None,
        }
        .is_some()
    }

    /// The colour of bold, headings and table headers, as `0xRRGGBB`.
    pub fn bold_colour(&self) -> u32 {
        if let Some(tint) = self.bold_tint { tint } else if self.accent_bold { crate::racks::ACCENT } else { crate::racks::TEXT_STRONG }
    }

    /// The colour of a reply's body text, as `0xRRGGBB`.
    pub fn reply_colour(&self) -> u32 {
        if self.strong_text { crate::racks::TEXT_STRONG } else { crate::racks::TEXT_REPLY }
    }
}

/// The app's own font, outside chats and terminals (`interface.font.*`).
#[derive(Clone, Debug, PartialEq)]
pub struct InterfaceType {
    pub size: f32,
    pub family: &'static str,
}

impl Default for InterfaceType {
    fn default() -> Self {
        InterfaceType { size: INTERFACE_FONT_SIZE, family: ".SystemUIFont" }
    }
}

const INTERFACE_FONT_SIZE: f32 = 14.;

impl InterfaceType {
    /// Take one setting's value; false when `key` is not one of these or the value is not one wheeld accepts.
    pub fn apply(&mut self, key: &str, value: &str) -> bool {
        match key {
            "interface.font.size" => value.trim().parse().ok().filter(|v| (12. ..=18.).contains(v)).map(|v| self.size = v),
            "interface.font.family" => font_family(value).map(|v| self.family = v),
            _ => None,
        }
        .is_some()
    }

    /// The window's rem size: 16 points at the default size.
    pub fn rem(&self) -> f32 {
        16. * self.size / INTERFACE_FONT_SIZE
    }
}

/// The face a `*.font.family` value draws in.
fn font_family(value: &str) -> Option<&'static str> {
    match value {
        // The Mac loads no rounded face with a bold by name, so rounded draws as the system's.
        "system" | "rounded" => Some(".SystemUIFont"),
        "serif" => Some("Charter"),
        "mono" => Some("Menlo"),
        _ => None,
    }
}

/// The rem size that draws the transcript's body text at `size` points; everything else in it
/// (tool lines, times, headings, gaps) is in rems too and keeps its proportion to the body.
pub fn chat_rem(size: f32) -> f32 {
    size / BODY_REMS
}

#[cfg(test)]
mod tests {
    #[test]
    fn interface_type_scales_the_rem_from_fourteen_points() {
        let mut t = super::InterfaceType::default();
        assert_eq!(t.rem(), 16.);
        assert!(t.apply("interface.font.size", "18"));
        assert!(!t.apply("interface.font.size", "30"));
        assert!(t.apply("interface.font.family", "serif"));
        assert_eq!((t.size, t.family), (18., "Charter"));
    }

    #[test]
    fn the_shared_chat_library_links_and_reads_an_event() {
        assert_eq!(
            wheel_chat::event_kind(r#"{"kind":"text","text":"hi"}"#.into()).as_deref(),
            Some("text")
        );
    }

    #[test]
    fn chat_font_size_reads_wheelds_range_and_draws_the_body_at_it() {
        use super::{CHAT_FONT_SIZE, chat_font_size, chat_rem};
        assert_eq!(chat_font_size("18"), Some(18.));
        assert_eq!(chat_font_size(" 10 "), Some(10.));
        assert_eq!(chat_font_size("9"), None);
        assert_eq!(chat_font_size("23"), None);
        assert_eq!(chat_font_size("big"), None);
        // The default draws as the window's own rem did before the setting was read.
        assert_eq!(chat_rem(CHAT_FONT_SIZE), 16.);
        assert_eq!(chat_rem(21.) * 0.875, 21.);
    }
    #[test]
    fn chat_type_takes_each_setting_and_refuses_what_wheeld_would() {
        let mut t = super::ChatType::default();
        for (key, value) in [("chat.font.size", "18"), ("chat.line_height", "1.2"), ("chat.paragraph_spacing", "4"), ("chat.font.family", "serif"), ("chat.bold.weight", "600"), ("chat.bold.color", "accent"), ("chat.text.color", "strong"), ("chat.images.inline", "false"), ("chat.images.max_height", "300"), ("chat.limit_width", "true"), ("code.wrap", "wrap")] {
            assert!(t.apply(key, value), "{key}");
        }
        assert_eq!(t, super::ChatType { size: 18., line_height: 1.2, paragraph_spacing: 4., family: "Charter", bold_weight: 600., accent_bold: true, strong_text: true, images_inline: false, image_max_height: 300., max_width: Some(736.), code_wrap: true, bold_tint: None });
        assert!(t.apply("chat.limit_width", "false"));
        assert_eq!(t.max_width, None);
        assert_eq!(super::ChatType::default().max_width, None);
        assert!(!t.apply("chat.bold.weight", "900"));
        assert!(!t.apply("chat.bold.color", "red"));
        assert!(!t.apply("chat.line_height", "3"));
        assert!(!t.apply("chat.font.family", "papyrus"));
        assert!(!t.apply("chat.density", "compact"));
    }
    #[test]
    fn the_inbox_block_stays_out_of_the_person_s_words() {
        let sent = "what happened?\n\n<wheel-inbox automated=\"true\">\nwheeld attached these.\n2026-11-22T23:39:18.515Z finished: w11206 finished its turn\n</wheel-inbox>";
        assert_eq!(super::without_inbox(sent), "what happened?");
        assert_eq!(super::without_inbox("just <wheel-inbox this"), "just <wheel-inbox this");
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn the_message_menu_matches_the_swift_one_and_opens_only_on_messages() {
        assert_eq!(MessageAction::lines(), ["Copy message", "Copy message as Markdown", "-", "Attach message as context"]);
        let mut t = Transcript::default();
        t.rows.push(Row::new(0, Kind::User { text: "hi".into(), queued: false }, None, None));
        t.rows.push(Row::new(1, Kind::Thought("hm".into()), None, None));
        t.rows.push(Row::new(2, Kind::Reply("**yes**".into()), None, None));
        assert_eq!(t.message_markdown(0), Some("hi"));
        assert_eq!(t.message_markdown(1), None);
        assert_eq!(t.message_markdown(2), Some("**yes**"));
        assert_eq!(t.message_markdown(3), None);
    }

    #[test]
    fn a_restart_keeps_the_conversation_until_the_agent_sends_it_again() {
        let attached = |state: &str, events: serde_json::Value| msg(json!({"ev":"agent_attached","agent":"a1","now":0,"state":{"phase":state},"events":events}));
        let said = json!([{"at_ms":1,"kind":"user","text":"show me","turn":1}]);
        let mut t = Transcript::default();
        t.on_message(&attached("ready", said.clone()), "a1");
        t.hold();
        assert!(!t.current());
        // The resuming agent answers first, with nothing.
        t.on_message(&attached("starting", json!([])), "a1");
        assert_eq!((t.rows.len(), t.current()), (1, false));
        t.on_message(&attached("ready", said), "a1");
        assert_eq!((t.rows.len(), t.current()), (1, true));
    }

    #[test]
    fn ready_with_no_resent_conversation_asks_again_and_takes_the_answer() {
        let attached = |state: &str, events: serde_json::Value| msg(json!({"ev":"agent_attached","agent":"a1","now":0,"state":{"phase":state},"events":events}));
        let mut t = Transcript::default();
        t.on_message(&attached("ready", json!([{"at_ms":1,"kind":"user","text":"show me","turn":1}])), "a1");
        t.hold();
        t.on_message(&attached("starting", json!([])), "a1");
        assert!(!t.take_reattach());
        t.on_message(&msg(json!({"ev":"agent_state_changed","agent":"a1","state":{"phase":"ready"}})), "a1");
        assert_eq!((t.rows.len(), t.current()), (1, false));
        assert!(t.take_reattach() && !t.take_reattach());
        // The conversation did not reopen, so the answer is empty.
        t.on_message(&attached("ready", json!([])), "a1");
        assert_eq!((t.rows.len(), t.current()), (0, true));
    }

    /// A card is a row of its own in the order it came, and a card of a type this build does not
    /// know is still a row (drawn as such) rather than dropped.
    #[test]
    fn a_card_is_its_own_row_where_it_came() {
        let mut t = Transcript::default();
        ev(&mut t, json!({"kind":"user","text":"show me","turn":1}));
        ev(&mut t, json!({"kind":"turn_start","turn":1}));
        ev(&mut t, json!({"kind":"text","text":"Here it is."}));
        ev(&mut t, json!({"kind":"card","card":{"type":"pane","pane":"p5"}}));
        ev(&mut t, json!({"kind":"card","card":{"type":"artifact","id":"k9","name":"board","scope":"project","space":"s1"}}));
        ev(&mut t, json!({"kind":"card","card":{"type":"hologram"}}));
        let kinds: Vec<_> = t.rows.iter().map(|r| r.kind.clone()).collect();
        assert_eq!(kinds[2], Kind::Card(CardRef::Pane { pane: "p5".into() }));
        assert_eq!(kinds[3], Kind::Card(CardRef::Artifact { id: "k9".into(), name: "board".into(), scope: wheel_proto::ArtifactScope::Project, space: Some("s1".into()) }));
        assert_eq!(kinds[4], Kind::Card(CardRef::Unknown));
        assert_eq!(kinds.len(), 5);
    }

    fn msg(wire: serde_json::Value) -> ServerMsg {
        serde_json::from_value(wire).unwrap()
    }
    fn ev(t: &mut Transcript, event: serde_json::Value) {
        t.on_message(&msg(json!({"ev":"agent","agent":"a1","event":event})), "a1");
    }
    /// Voice mode speaks the whole last turn's replies, not the turns before it.
    #[test]
    fn last_reply_joins_the_last_turns_replies() {
        let mut t = Transcript::default();
        assert_eq!(t.last_reply(), None);
        for (turn, prompt) in [(1, "one"), (2, "two")] {
            ev(&mut t, json!({"kind":"user","text":prompt,"turn":turn}));
            ev(&mut t, json!({"kind":"turn_start","turn":turn}));
            ev(&mut t, json!({"kind":"text","text":format!("first of {prompt}")}));
            ev(&mut t, json!({"kind":"tool_call","id":format!("t{turn}"),"title":"Read","tool_kind":"read","status":"completed"}));
            ev(&mut t, json!({"kind":"text","text":format!("last of {prompt}")}));
            ev(&mut t, json!({"kind":"turn_end","turn":turn,"stop_reason":"end_turn"}));
        }
        assert_eq!(t.last_reply().as_deref(), Some("first of two\n\nlast of two"));
        ev(&mut t, json!({"kind":"user","text":"three","turn":3}));
        ev(&mut t, json!({"kind":"turn_start","turn":3}));
        assert_eq!(t.last_reply(), None);
    }
    #[test]
    fn rewind_needs_a_later_turn_and_an_idle_agent() {
        let mut t = Transcript::default();
        for turn in [1, 2] {
            ev(&mut t, json!({"kind":"user","text":"p","turn":turn}));
            ev(&mut t, json!({"kind":"turn_start","turn":turn}));
            ev(&mut t, json!({"kind":"text","text":"r"}));
            ev(&mut t, json!({"kind":"turn_end","turn":turn,"stop_reason":"end_turn"}));
        }
        t.state = "ready".into();
        let first = t.rows.iter().position(|r| matches!(r.kind, Kind::User { .. })).unwrap();
        assert_eq!(t.rewind_turns(first, true), Some(1));
        assert_eq!(t.rewind_turns(t.rows.len() - 1, true), None, "the end of the conversation has nothing to drop");
        assert_eq!(t.rewind_turns(first, false), None);
    }

    /// The fork button's rules (`ChatFork.swift`, `lastRepliesOfFinishedTurns`): each reply forks
    /// through the prompts at or above it, the running turn's replies do not, a reply before any
    /// prompt does not, and only the last reply of a finished turn keeps a line under it, a
    /// reply before any prompt included (its line holds copy and play).
    #[test]
    fn fork_turns_and_turn_ends() {
        let mut t = Transcript::default();
        ev(&mut t, json!({"kind":"text","text":"hello before any prompt"}));
        for (turn, prompt) in [(1, "one"), (2, "two")] {
            ev(&mut t, json!({"kind":"user","text":prompt,"turn":turn}));
            ev(&mut t, json!({"kind":"turn_start","turn":turn}));
            ev(&mut t, json!({"kind":"text","text":format!("first of {prompt}")}));
            ev(&mut t, json!({"kind":"tool_call","id":format!("t{turn}"),"title":"Read","tool_kind":"read","status":"completed"}));
            ev(&mut t, json!({"kind":"text","text":format!("last of {prompt}")}));
            ev(&mut t, json!({"kind":"turn_end","turn":turn,"stop_reason":"end_turn"}));
        }
        t.state = "ready".into();
        let replies: Vec<usize> = t.rows.iter().enumerate().filter(|(_, r)| matches!(r.kind, Kind::Reply(_))).map(|(i, _)| i).collect();
        assert_eq!(replies.len(), 5, "{:?}", kinds(&t));
        assert_eq!(replies.iter().map(|&i| t.fork_turns(i, true)).collect::<Vec<_>>(), vec![None, Some(1), Some(1), Some(2), Some(2)]);
        assert_eq!(t.fork_turns(replies[1], false), None);
        assert_eq!(t.turn_ends(), vec![replies[0], replies[2], replies[4]]);
        // A third turn running: its replies cannot fork and the second turn's end keeps its line.
        ev(&mut t, json!({"kind":"user","text":"three","turn":3}));
        ev(&mut t, json!({"kind":"turn_start","turn":3}));
        ev(&mut t, json!({"kind":"text","text":"working on three"}));
        t.state = "busy".into();
        let running = t.rows.len() - 1;
        assert!(matches!(t.rows[running].kind, Kind::Reply(_)));
        assert_eq!(t.fork_turns(running, true), None);
        assert!(!t.ends_turn(running));
        assert_eq!(t.turn_ends(), vec![replies[0], replies[2], replies[4]]);
        // A message queued behind the running turn ends nothing and leaves it running.
        ev(&mut t, json!({"kind":"user","text":"four","turn":4}));
        assert!(!t.ends_turn(running));
        assert_eq!(t.fork_turns(running, true), None);
        assert_eq!(t.turn_ends(), vec![replies[0], replies[2], replies[4]]);
        assert_eq!(t.turn_ends(), (0..t.rows.len()).filter(|&i| t.ends_turn(i)).collect::<Vec<_>>());
        // Once it is over, its last reply forks through three turns.
        t.state = "ready".into();
        assert!(t.ends_turn(running));
        assert_eq!(t.fork_turns(running, true), Some(3));
        assert_eq!(t.turn_ends(), vec![replies[0], replies[2], replies[4], running]);
    }

    fn kinds(t: &Transcript) -> Vec<&Kind> {
        t.rows.iter().map(|r| &r.kind).collect()
    }
    fn user(text: &str, queued: bool) -> Kind {
        Kind::User { text: text.into(), queued }
    }

    #[test]
    fn attach_replaces_and_chunks_merge() {
        let mut t = Transcript::default();
        ev(&mut t, json!({"kind":"text","text":"stale"}));
        assert!(t.on_message(&msg(json!({"ev":"agent_attached","agent":"a1","state":{"phase":"ready"},"now":0,"events":[
            {"kind":"user","turn":1,"text":"hi"},{"kind":"turn_start","turn":1},{"kind":"text","text":"hel"},{"kind":"text","text":"lo"},
            {"kind":"tool_call","id":"c1","title":"ls","tool_kind":"execute","status":"running"}]})), "a1"));
        ev(&mut t, json!({"kind":"tool_update","id":"c1","status":"completed"}));
        assert_eq!(t.state, "ready");
        assert_eq!(kinds(&t), vec![&user("hi", false), &Kind::Reply("hello".into()),
            &Kind::Tool { id: "c1".into(), title: "ls".into(), kind: "execute".into(), status: "completed".into(), content: vec![], detail: None }]);
        assert!(!t.rows[2].open);
    }

    #[test]
    fn tools_done_names_each_finished_call_once_with_its_files() {
        let mut t = Transcript::default();
        ev(&mut t, json!({"kind":"tool_call","id":"c1","title":"Edit src/a.rs","tool_kind":"edit","status":"running"}));
        ev(&mut t, json!({"kind":"tool_call","id":"c2","title":"ls","tool_kind":"execute","status":"running"}));
        assert_eq!(t.tools_done().count(), 0);
        let taken = t.tool_events;
        ev(&mut t, json!({"kind":"tool_update","id":"c1","status":"completed","content":[{"type":"diff","path":"src/b.rs","new_text":"x"},{"type":"text","text":"wrote docs/c.md"}]}));
        let done: Vec<(&str, String)> = t.tools_done().map(|(id, text)| (id, text())).collect();
        assert_eq!(done, vec![("c1", "Edit src/a.rs\nsrc/b.rs\nwrote docs/c.md".to_owned())]);
        // The client walks the calls again only when this moved: a finished call moves it, text does not.
        assert!(t.tool_events > taken);
        let taken = t.tool_events;
        ev(&mut t, json!({"kind":"text","text":"done"}));
        assert_eq!(t.tool_events, taken);
    }

    #[test]
    fn a_message_waits_at_the_bottom_until_its_turn_starts() {
        let mut t = Transcript::default();
        ev(&mut t, json!({"kind":"user","turn":1,"text":"first"}));
        ev(&mut t, json!({"kind":"turn_start","turn":1}));
        ev(&mut t, json!({"kind":"user","turn":2,"text":"second"}));
        ev(&mut t, json!({"kind":"user","turn":3,"text":"third"}));
        ev(&mut t, json!({"kind":"text","text":"reply one"}));
        assert_eq!(kinds(&t), vec![&user("first", false), &Kind::Reply("reply one".into()), &user("second", true), &user("third", true)]);
        ev(&mut t, json!({"kind":"turn_end","turn":1,"stop_reason":"end_turn"}));
        ev(&mut t, json!({"kind":"turn_start","turn":2}));
        assert_eq!(kinds(&t), vec![&user("first", false), &Kind::Reply("reply one".into()), &user("second", false), &user("third", true)]);
    }

    #[test]
    fn a_retract_removes_a_queued_or_unanswered_message() {
        let mut t = Transcript::default();
        ev(&mut t, json!({"kind":"user","turn":1,"text":"go"}));
        ev(&mut t, json!({"kind":"user","turn":2,"text":"queued"}));
        ev(&mut t, json!({"kind":"turn_start","turn":1}));
        ev(&mut t, json!({"kind":"retract","turn":2}));
        assert_eq!(kinds(&t), vec![&user("go", false)]);
        ev(&mut t, json!({"kind":"retract","turn":1}));
        assert!(t.rows.is_empty());
    }

    #[test]
    fn a_retract_removes_a_running_message_that_later_events_followed() {
        let mut t = Transcript::default();
        ev(&mut t, json!({"kind":"user","turn":1,"text":"go"}));
        ev(&mut t, json!({"kind":"turn_start","turn":1}));
        ev(&mut t, json!({"kind":"mode","mode":"plan"}));
        assert_eq!(t.unanswered_turn(), None);
        assert_eq!(t.last_started_message(), Some((1, "go")));
        ev(&mut t, json!({"kind":"retract","turn":1}));
        assert!(!t.rows.iter().any(|r| matches!(r.kind, Kind::User { .. })));
    }

    #[test]
    fn a_queued_reload_waits_below_the_queued_messages_until_its_retract() {
        let mut t = Transcript::default();
        ev(&mut t, json!({"kind":"user","turn":1,"text":"go"}));
        ev(&mut t, json!({"kind":"turn_start","turn":1}));
        ev(&mut t, json!({"kind":"user","turn":2,"text":"before"}));
        ev(&mut t, json!({"kind":"reload","turn":3,"text":"Reload with CLAUDE_CONFIG_DIR=~/.claude-work"}));
        ev(&mut t, json!({"kind":"text","text":"working"}));
        let reload = Kind::Reload { text: "Reload with CLAUDE_CONFIG_DIR=~/.claude-work".into() };
        assert_eq!(kinds(&t), vec![&user("go", false), &Kind::Reply("working".into()), &user("before", true), &reload]);
        assert_eq!(t.queued_turns(), &[2, 3]);
        assert_eq!(t.user_text(3), None, "a reload has no text to edit");
        ev(&mut t, json!({"kind":"retract","turn":3}));
        assert_eq!(t.queued_turns(), &[2]);
        assert_eq!(kinds(&t), vec![&user("go", false), &Kind::Reply("working".into()), &user("before", true)]);
    }

    #[test]
    fn tool_content_and_a_failed_update_land_on_the_rows_call() {
        let mut t = Transcript::default();
        ev(&mut t, json!({"kind":"tool_call","id":"e1","title":"Edit src/a.rs","tool_kind":"edit","status":"running",
            "content":[{"type":"diff","path":"src/a.rs","old_text":"one\n","new_text":"two\n"}]}));
        ev(&mut t, json!({"kind":"tool_call","id":"b1","title":"make build","tool_kind":"execute","status":"running"}));
        ev(&mut t, json!({"kind":"tool_update","id":"b1","status":"failed","content":[{"type":"text","text":"\nmake: *** [build] Error 2\nsecond"}]}));
        ev(&mut t, json!({"kind":"tool_update","id":"e1","status":"completed"}));
        let Kind::Tool { title, kind, status, content, detail, .. } = &t.rows[0].kind else { panic!() };
        let edit = ToolRow::new(title, kind, status, content, detail.as_deref());
        assert_eq!((edit.glyph, edit.label.as_str(), edit.added, edit.removed), ("✎", "Edited a.rs", Some(1), Some(1)));
        assert_eq!(ToolRow::diff_paths(content), vec!["src/a.rs"]);
        let Kind::Tool { title, kind, status, content, detail, .. } = &t.rows[1].kind else { panic!() };
        let build = ToolRow::new(title, kind, status, content, detail.as_deref());
        assert_eq!((build.label.as_str(), build.reason.as_deref()), ("Ran make build", Some("make: *** [build] Error 2")));
        assert!(t.rows.iter().all(|r| !r.open));
    }

    #[test]
    fn tool_labels_read_as_sentences() {
        let l = |title: &str, kind: &str| ToolRow::new(title, kind, "completed", &[], None).label;
        assert_eq!(l("Read src/model.go", "read"), "Read model.go");
        assert_eq!(l("Read src/dir/", "read"), "Read dir");
        assert_eq!(l("grep addSuggestions in src/model_test.go", "search"), "Searched for addSuggestions in model_test.go");
        assert_eq!(l("Find **/*.go", "search"), "Searched for files matching **/*.go");
        assert_eq!(l("Skill implement", "skill"), "Used the implement skill");
        assert_eq!(l("mcp__github__list_issues", "mcp"), "GitHub: List issues");
        assert_eq!(ToolRow::new("cargo test", "execute", "completed", &[], Some("Run the tests")).label, "cargo test");
        // A row is one line, whatever the command holds.
        assert_eq!(l("python3 - <<EOF\nimport json\nEOF", "execute"), "Ran python3 - <<EOF import json EOF");
        let created = [ToolContent::Diff { path: "src/new.go".into(), old_text: None, new_text: "a\nb\n".into() }];
        let w = ToolRow::new("Write src/new.go", "edit", "completed", &created, None);
        assert_eq!((w.glyph, w.label.as_str(), w.added, w.removed), ("✚", "Created new.go", Some(2), Some(0)));
    }

    #[test]
    fn a_thought_closes_when_the_turn_moves_on_and_a_turn_end_adds_its_notice() {
        let mut t = Transcript::default();
        ev(&mut t, json!({"kind":"thought","text":"Planning "}));
        ev(&mut t, json!({"kind":"thought","text":"the change."}));
        assert!(t.rows[0].open);
        ev(&mut t, json!({"kind":"text","text":"Done."}));
        assert!(!t.rows[0].open);
        ev(&mut t, json!({"kind":"plan","entries":[{"content":"a","status":"pending"}]}));
        ev(&mut t, json!({"kind":"plan","entries":[{"content":"a","status":"completed"}]}));
        ev(&mut t, json!({"kind":"mode","mode":"plan"}));
        ev(&mut t, json!({"kind":"turn_end","turn":1,"stop_reason":"max_tokens"}));
        ev(&mut t, json!({"kind":"error","message":"boom"}));
        assert_eq!(kinds(&t), vec![&Kind::Thought("Planning the change.".into()), &Kind::Reply("Done.".into()),
            &Kind::Plan(vec![PlanItem { content: "a".into(), status: "completed".into() }]), &Kind::Mode("plan".into()),
            &Kind::Notice("Turn ended: Stopped at its length limit".into()), &Kind::Error("boom".into())]);
        assert_eq!(stop_reason_words("some_odd_reason").as_deref(), Some("Some Odd Reason"));
        assert_eq!(stop_reason_words("end_turn"), None);
    }

    #[test]
    fn state_names_follow_the_wire_phase() {
        let mut t = Transcript::default();
        t.on_message(&msg(json!({"ev":"agent_state_changed","agent":"a1","state":{"phase":"gave_up","tries":3,"message":"x"}})), "a1");
        assert_eq!(t.state, "gave_up");
        t.on_message(&msg(json!({"ev":"agent_state_changed","agent":"a1","state":{"phase":"busy","queued":1}})), "a1");
        assert!(t.busy());
    }

    #[test]
    fn an_unknown_event_kind_and_phase_keep_the_rest_of_the_transcript() {
        let mut t = Transcript::default();
        t.on_message(&msg(json!({"ev":"agent_attached","agent":"a1","now":0,"state":{"phase":"dreaming","depth":2},"events":[
            {"kind":"user","turn":1,"text":"hi"},{"kind":"turn_start","turn":1},{"kind":"text","text":"Hello"},
            {"kind":"hologram","at":5,"frames":3},{"kind":"text","text":" there."},{"kind":"turn_end","turn":1,"stop_reason":"end_turn"}]})), "a1");
        assert_eq!(t.state, "dreaming");
        assert_eq!(kinds(&t), vec![&Kind::User { text: "hi".into(), queued: false }, &Kind::Reply("Hello there.".into())]);
        t.on_message(&msg(json!({"ev":"agent_state_changed","agent":"a1","state":{"phase":"ready"}})), "a1");
        assert_eq!(t.state, "ready");
    }

    #[test]
    fn another_agents_events_are_ignored() {
        let mut t = Transcript::default();
        assert!(!t.on_message(&msg(json!({"ev":"agent","agent":"a2","event":{"kind":"text","text":"x"}})), "a1"));
        assert!(t.rows.is_empty());
    }

    #[test]
    fn the_first_changed_row_is_taken_once() {
        let mut t = Transcript::default();
        ev(&mut t, json!({"kind":"text","text":"a"}));
        ev(&mut t, json!({"kind":"tool_call","id":"c1","title":"Read x","tool_kind":"read","status":"pending"}));
        ev(&mut t, json!({"kind":"text","text":"b"}));
        assert_eq!(t.take_changed(), Some(0));
        assert_eq!(t.take_changed(), None);
        ev(&mut t, json!({"kind":"text","text":"c"}));
        assert_eq!(t.take_changed(), Some(2));
        ev(&mut t, json!({"kind":"tool_update","id":"c1","status":"completed"}));
        ev(&mut t, json!({"kind":"text","text":"d"}));
        assert_eq!(t.take_changed(), Some(1));
        ev(&mut t, json!({"kind":"user","turn":4,"text":"later"}));
        ev(&mut t, json!({"kind":"retract","turn":4}));
        assert_eq!(t.take_changed(), Some(3));
    }

    #[test]
    fn a_revised_reply_replaces_its_streamed_chunks() {
        let mut t = Transcript::default();
        ev(&mut t, json!({"kind":"text","text":"draft"}));
        ev(&mut t, json!({"kind":"text_revised","streamed":"draft","text":"final"}));
        assert_eq!(kinds(&t), vec![&Kind::Reply("final".into())]);
    }

    #[test]
    fn stamped_events_give_the_shared_library_the_times_it_words_a_finished_turn_from() {
        let mut t = Transcript::default();
        let at = |t: &mut Transcript, ms: u64, event: serde_json::Value| {
            let mut event = event;
            event["at"] = json!(ms);
            t.stamped(&serde_json::from_value(event).unwrap());
        };
        t.clock_offset = 0.;
        at(&mut t, 100_000, json!({"kind":"user","turn":1,"text":"go"}));
        at(&mut t, 100_000, json!({"kind":"turn_start","turn":1}));
        at(&mut t, 101_000, json!({"kind":"thought","text":"hm"}));
        at(&mut t, 102_000, json!({"kind":"tool_call","id":"c1","title":"Edit /s/x.txt","tool_kind":"edit","status":"pending",
            "content":[{"type":"diff","path":"x.txt","old_text":"one\n","new_text":"two\n"}]}));
        at(&mut t, 103_000, json!({"kind":"tool_update","id":"c1","status":"completed"}));
        at(&mut t, 104_000, json!({"kind":"text","text":"done"}));
        at(&mut t, 112_000, json!({"kind":"turn_end","turn":1,"stop_reason":"end_turn"}));
        let lines = wheel_chat::chat_lines(t.chat_rows(), wheel_chat::ChatLayout::default(), false, 200.);
        let words: Vec<&str> = lines.iter().map(|l| l.words.as_str()).collect();
        assert_eq!(words, ["user", "Worked for 12s +1 \u{2212}1", "agent", "Edited 1 file +1 \u{2212}1 | x.txt +1 \u{2212}1"]);
        // A pane card shows the last words, not the tags that close round them.
        at(&mut t, 113_000, json!({"kind":"text","text":"\n\n<grid>\n<box>**Run the tests** <badge>Low</badge></box>\n</grid>"}));
        assert_eq!(latest_reply(&t, 1).as_deref(), Some("**Run the tests** Low"));
        // While the call runs, the work line says what it is doing and the card waits.
        let mut t = Transcript::default();
        at(&mut t, 100_000, json!({"kind":"user","turn":1,"text":"go"}));
        at(&mut t, 100_000, json!({"kind":"turn_start","turn":1}));
        at(&mut t, 101_000, json!({"kind":"tool_call","id":"c1","title":"ls","tool_kind":"execute","status":"in_progress"}));
        let lines = wheel_chat::chat_lines(t.chat_rows(), wheel_chat::ChatLayout::default(), true, 105.);
        assert_eq!(lines.iter().map(|l| l.words.as_str()).collect::<Vec<_>>(), ["user", "Running 1 command"]);
    }
}

/// A pane card's body (`wheel agent card`): the request its agent waits on, else the last
/// `lines` lines of the agent's latest reply, else the pane's status.
pub fn card_body(perm_title: Option<&str>, transcript: Option<&Transcript>, status: Option<&wheel_proto::PaneStatus>, lines: usize) -> String {
    if let Some(title) = perm_title {
        let title = &wheel_chat::mcp::request_title(title.to_owned());
        return title.to_owned();
    }
    transcript.and_then(|t| latest_reply(t, lines)).or_else(|| status.map(crate::status::label)).unwrap_or_default()
}

/// The last `lines` lines of the latest reply in `t`.
pub fn latest_reply(t: &Transcript, lines: usize) -> Option<String> {
    let text = t.rows.iter().rev().find_map(|r| match &r.kind {
        Kind::Reply(x) if !x.trim().is_empty() => Some(x.trim()),
        _ => None,
    })?;
    // Read whole: whether a tag draws depends on the lines before it.
    let plain = wheel_chat::tags::without_tags(text.to_owned());
    let mut last: Vec<&str> = plain.rsplit('\n').filter(|l| !l.trim().is_empty()).take(lines.max(1)).collect();
    last.reverse();
    (!last.is_empty()).then(|| last.join("\n"))
}
