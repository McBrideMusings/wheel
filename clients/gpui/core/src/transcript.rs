//! An agent pane's conversation as the daemon streams it: `agent_attached` carries the
//! transcript so far, then `agent` events follow, text arriving in chunks.
//!
//! The fold mirrors WheelKit's `Transcript` (`apple/WheelKit/Sources/WheelKit/Transcript.swift`):
//! a message the person sends sits at the bottom as queued until its `turn_start` moves it into
//! place, the turn's rows follow it, a retract takes a message back, tool calls update in place
//! by id, the one plan row is replaced whole, and a turn's end or an error closes everything open.
use std::collections::HashMap;
use wheel_proto::{AgentEvent, AgentFooter, CardRef, ConfigOption, ContextUse, PlanItem, ServerMsg, ToolContent};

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
}

/// Statuses after which a tool call does no more work.
fn is_final(status: &str) -> bool {
    matches!(status, "completed" | "failed")
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transcript {
    pub rows: Vec<Row>,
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
    /// these texts name are asked about again. The text is built only when called, as this is
    /// walked on every frame and nearly every call has been taken before.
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
            ServerMsg::AgentAttached { agent: a, state, events, config, context, .. } if a == agent => {
                self.context = *context;
                self.config = crate::footer::sorted_config(config);
                self.rows.clear();
                self.touch(0);
                self.replaced = true;
                self.attaches += 1;
                self.tool_rows.clear();
                self.plan_row = None;
                self.queued_turns.clear();
                self.unanswered_turn = None;
                self.state = state.phase().to_owned();
                for event in events {
                    self.event(&event.event);
                }
                true
            }
            ServerMsg::Agent { agent: a, event } if a == agent => {
                self.event(&event.event);
                true
            }
            ServerMsg::AgentStateChanged { agent: a, state } if a == agent => {
                self.state = state.phase().to_owned();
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
    pub fn user_text(&self, turn: u64) -> Option<&str> {
        self.rows.iter().rev().find(|r| r.turn == Some(turn)).and_then(|r| match &r.kind {
            Kind::User { text, .. } => Some(text.as_str()),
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

    fn append(&mut self, kind: Kind) -> usize {
        let at = self.settled();
        self.rows.insert(at, Row { id: self.next_id, kind, turn: None, open: false });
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

    fn close_all(&mut self) {
        for row in &mut self.rows {
            row.open = false;
        }
    }

    pub fn event(&mut self, event: &AgentEvent) {
        // A thought ends when its turn moves on to something else: a reply, a tool call, a plan,
        // or the turn's end. An update to an earlier call, or a later message being queued, is not
        // the turn moving on.
        if matches!(event, AgentEvent::Text { .. } | AgentEvent::ToolCall { .. } | AgentEvent::Plan { .. } | AgentEvent::Mode { .. } | AgentEvent::Card { .. } | AgentEvent::TurnEnd { .. } | AgentEvent::Error { .. })
            && let Some(last) = self.last_settled()
            && matches!(self.rows[last].kind, Kind::Thought(_))
        {
            self.rows[last].open = false;
        }
        // Only an event that answers the turn clears it; one this build cannot read answers nothing.
        if !matches!(event, AgentEvent::User { .. } | AgentEvent::Reload { .. } | AgentEvent::TurnStart { .. } | AgentEvent::Retract { .. } | AgentEvent::TextRevised { .. } | AgentEvent::ThoughtRevised { .. } | AgentEvent::Unknown(_)) {
            self.unanswered_turn = None;
        }
        match event {
            AgentEvent::User { turn, text } => {
                self.touch(self.rows.len());
                self.rows.push(Row { id: self.next_id, kind: Kind::User { text: without_inbox(text), queued: true }, turn: Some(*turn), open: false });
                self.next_id += 1;
                self.queued_turns.push(*turn);
            }
            AgentEvent::Reload { turn, text } => {
                self.touch(self.rows.len());
                self.rows.push(Row { id: self.next_id, kind: Kind::Reload { text: text.clone() }, turn: Some(*turn), open: false });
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
                } else if self.unanswered_turn == Some(*turn) {
                    let settled = self.settled();
                    if let Some(index) = self.rows[..settled].iter().rposition(|r| r.turn == Some(*turn)) {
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
                    self.append(Kind::Reply(text.clone()));
                }
            },
            AgentEvent::Thought { text } => match self.last_settled().map(|i| (i, &mut self.rows[i])) {
                Some((i, Row { kind: Kind::Thought(t), open: true, .. })) => {
                    t.push_str(text);
                    self.touch(i);
                }
                _ => {
                    let at = self.append(Kind::Thought(text.clone()));
                    self.rows[at].open = true;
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
                // A second call with the same id takes over the id; the earlier row gets no more updates.
                if let Some(&earlier) = self.tool_rows.get(id) {
                    self.rows[earlier].open = false;
                }
                let at = self.append(Kind::Tool { id: id.clone(), title: title.clone(), kind: tool_kind.clone(), status: status.clone(), content: content.clone(), detail: detail.clone() });
                self.rows[at].open = !is_final(status);
                self.tool_rows.insert(id.clone(), at);
            }
            AgentEvent::ToolUpdate { id, title: new_title, status: new_status, content: new_content, .. } => {
                let Some(&at) = self.tool_rows.get(id) else { return };
                let Row { kind: Kind::Tool { title, status, content, .. }, open, .. } = &mut self.rows[at] else { return };
                if let Some(t) = new_title {
                    *title = t.clone();
                }
                if let Some(s) = new_status {
                    *status = s.clone();
                    if is_final(s) {
                        *open = false;
                    }
                }
                if let Some(c) = new_content {
                    *content = c.clone();
                }
                self.touch(at);
            }
            AgentEvent::Plan { entries } => match self.plan_row {
                Some(at) => {
                    self.rows[at].kind = Kind::Plan(entries.clone());
                    self.touch(at);
                }
                None => self.plan_row = Some(self.append(Kind::Plan(entries.clone()))),
            },
            AgentEvent::Mode { mode } => {
                self.append(Kind::Mode(mode.clone()));
            }
            AgentEvent::Card { card } => {
                self.append(Kind::Card(card.clone()));
            }
            AgentEvent::TurnEnd { stop_reason, .. } => {
                self.close_all();
                if let Some(words) = stop_reason_words(stop_reason) {
                    self.append(Kind::Notice(format!("Turn ended: {words}")));
                }
            }
            AgentEvent::Error { message, .. } => {
                // A failed turn, or an agent that stopped: nothing it started is still running.
                self.close_all();
                self.append(Kind::Error(message.clone()));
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

/// What a tool row shows (WheelKit's `ToolRowInfo`): a glyph for the kind of action, a sentence,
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
    pub fn new(title: &str, kind: &str, status: &str, content: &[ToolContent], detail: Option<&str>) -> Self {
        let diffs: Vec<(&str, Option<&str>, &str)> = content
            .iter()
            .filter_map(|c| match c {
                ToolContent::Diff { path, old_text, new_text } => Some((path.as_str(), old_text.as_deref(), new_text.as_str())),
                _ => None,
            })
            .collect();
        let creates = diffs.first().is_some_and(|d| d.1.is_none());
        let (added, removed) = if diffs.is_empty() || status == "failed" {
            (None, None)
        } else {
            let (mut a, mut r) = (0, 0);
            for (_, old, new) in &diffs {
                let (x, y) = line_counts(*old, new);
                a += x;
                r += y;
            }
            (Some(a), Some(r))
        };
        let reason = (status == "failed").then(|| failure_reason(content)).flatten();
        Self { glyph: glyph(kind, creates), label: label(&title.replace(['\r', '\n'], " "), kind, creates, detail.is_some()), added, removed, reason }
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

fn label(title: &str, kind: &str, creates: bool, described: bool) -> String {
    let rest = |prefix: &str| title.strip_prefix(prefix).map(str::to_owned);
    let name = |path: &str| path.rsplit('/').find(|p| !p.is_empty()).unwrap_or(path).to_owned();
    match kind {
        "execute" => if described { title.to_owned() } else { format!("Ran {title}") },
        "read" => rest("Read ").map(|p| format!("Read {}", name(&p))).unwrap_or_else(|| title.to_owned()),
        "edit" => {
            if let Some(path) = rest("Edit ") {
                return format!("Edited {}", name(&path));
            }
            if let Some(path) = rest("Write ") {
                return format!("{} {}", if creates { "Created" } else { "Edited" }, name(&path));
            }
            title.to_owned()
        }
        "delete" => rest("Delete ").map(|p| format!("Deleted {}", name(&p))).unwrap_or_else(|| title.to_owned()),
        "search" => {
            if let Some(pattern) = rest("grep ") {
                // `grep <pattern> in <path>`: the path is named by its last component.
                return match pattern.rfind(" in ") {
                    Some(at) => format!("Searched for {} in {}", &pattern[..at], name(&pattern[at + 4..])),
                    None => format!("Searched for {pattern}"),
                };
            }
            if let Some(pattern) = rest("Find ") {
                return format!("Searched for files matching {pattern}");
            }
            title.to_owned()
        }
        "fetch" => {
            if let Some(url) = rest("Fetch ") {
                return format!("Fetched {url}");
            }
            if let Some(query) = rest("Search ") {
                return format!("Searched the web for {query}");
            }
            title.to_owned()
        }
        "skill" => rest("Skill ").map(|s| format!("Used the {s} skill")).unwrap_or_else(|| title.to_owned()),
        "mcp" => {
            // `mcp__server__tool` reads `server: tool`.
            let parts: Vec<&str> = title.split("__").collect();
            if parts.len() >= 3 && parts[0] == "mcp" { format!("{}: {}", parts[1], parts[2..].join("__")) } else { title.to_owned() }
        }
        _ => title.to_owned(),
    }
}

/// The first non-empty line of a failed call's output, at most 80 characters.
fn failure_reason(content: &[ToolContent]) -> Option<String> {
    for c in content {
        if let ToolContent::Text { text } = c
            && let Some(line) = text.lines().map(str::trim).find(|l| !l.is_empty())
        {
            let chars: Vec<char> = line.chars().collect();
            return Some(if chars.len() > 80 { chars[..79].iter().collect::<String>() + "…" } else { line.to_owned() });
        }
    }
    None
}

/// The largest LCS table built; past it every differing line counts as changed (WheelKit's
/// `LineDiff.tableLimit`).
const TABLE_LIMIT: usize = 4_000_000;

/// The lines added and removed going from `old` to `new`: the common prefix and suffix are
/// dropped, then the longest common subsequence of what differs (what WheelKit's `LineDiff`
/// counts).
pub fn line_counts(old: Option<&str>, new: &str) -> (usize, usize) {
    let a: Vec<&str> = old.map(|o| o.lines().collect()).unwrap_or_default();
    let b: Vec<&str> = new.lines().collect();
    let mut start = 0;
    while start < a.len() && start < b.len() && a[start] == b[start] {
        start += 1;
    }
    let (mut end_a, mut end_b) = (a.len(), b.len());
    while end_a > start && end_b > start && a[end_a - 1] == b[end_b - 1] {
        end_a -= 1;
        end_b -= 1;
    }
    let (x, y) = (&a[start..end_a], &b[start..end_b]);
    if x.len() * y.len() > TABLE_LIMIT {
        return (y.len(), x.len());
    }
    let mut table = vec![vec![0usize; y.len() + 1]; x.len() + 1];
    for i in (0..x.len()).rev() {
        for j in (0..y.len()).rev() {
            table[i][j] = if x[i] == y[j] { table[i + 1][j + 1] + 1 } else { table[i + 1][j].max(table[i][j + 1]) };
        }
    }
    let common = table[0][0];
    (y.len() - common, x.len() - common)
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

/// The rem size that draws the transcript's body text at `size` points; everything else in it
/// (tool lines, times, headings, gaps) is in rems too and keeps its proportion to the body.
pub fn chat_rem(size: f32) -> f32 {
    size / BODY_REMS
}

#[cfg(test)]
mod tests {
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
        t.rows.push(Row { id: 0, kind: Kind::User { text: "hi".into(), queued: false }, turn: None, open: false });
        t.rows.push(Row { id: 1, kind: Kind::Thought("hm".into()), turn: None, open: false });
        t.rows.push(Row { id: 2, kind: Kind::Reply("**yes**".into()), turn: None, open: false });
        assert_eq!(t.message_markdown(0), Some("hi"));
        assert_eq!(t.message_markdown(1), None);
        assert_eq!(t.message_markdown(2), Some("**yes**"));
        assert_eq!(t.message_markdown(3), None);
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
        ev(&mut t, json!({"kind":"tool_update","id":"c1","status":"completed","content":[{"type":"diff","path":"src/b.rs","new_text":"x"},{"type":"text","text":"wrote docs/c.md"}]}));
        let done: Vec<(&str, String)> = t.tools_done().map(|(id, text)| (id, text())).collect();
        assert_eq!(done, vec![("c1", "Edit src/a.rs\nsrc/b.rs\nwrote docs/c.md".to_owned())]);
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
        assert_eq!(line_counts(Some("a\nb\nc\nd\n"), "a\nx\nc\nd\ne\n"), (2, 1));
        assert_eq!(l("grep addSuggestions in src/model_test.go", "search"), "Searched for addSuggestions in model_test.go");
        assert_eq!(l("Find **/*.go", "search"), "Searched for files matching **/*.go");
        assert_eq!(l("Skill implement", "skill"), "Used the implement skill");
        assert_eq!(l("mcp__github__list_issues", "mcp"), "github: list_issues");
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
}
