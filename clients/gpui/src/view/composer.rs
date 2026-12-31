//! The composer's command list and the queue's actions (`Composer.swift`'s `SkillList`, and
//! `RowView.swift`'s `UserMessage`): the agent's commands listed when the draft starts with its
//! prefix, and Send now, Edit, Remove and Clear queue on the messages waiting behind a turn.
//! The model is `crate::composer`.
use super::*;
use crate::composer::{self, Command, Picker, PlusAction, Tray};
use serde_json::{Value, json};
use gpui::{rems, ExternalPaths, Focusable as _, img};
use std::path::PathBuf;

/// A picture's square above the composer's text, the width of another file's chip, the space
/// between them, and the rows shown before the tray scrolls.
const THUMB: f32 = 64.;
const CHIP: f32 = 220.;
const GAP: f32 = 6.;
const TRAY_ROWS: usize = 3;

/// Whether `item` shows as its picture; a failed one keeps the chip that says why.
fn pictured(item: &composer::Attachment) -> bool {
    item.thumbnail.is_some() && item.failed.is_none()
}

/// The room the tray takes above `tray`'s composer `width` wide: its rows as they wrap, none
/// while it holds nothing.
pub(super) fn chips_height(tray: Option<&Tray>, width: f32) -> f32 {
    let Some(tray) = tray.filter(|t| !t.is_empty()) else { return 0. };
    let (mut rows, mut used) = (1, 0.);
    for item in tray.items() {
        let w = if pictured(item) { THUMB } else { CHIP };
        if used > 0. && used + GAP + w > width {
            rows += 1;
            used = w;
        } else {
            used += if used > 0. { GAP + w } else { w };
        }
    }
    // Past the last row, half of the next shows, so a person sees there is more to scroll to.
    let peek = if rows > TRAY_ROWS { THUMB / 2. } else { 0. };
    rows.min(TRAY_ROWS) as f32 * (THUMB + GAP) + peek + 4.
}

/// The hint line above the composer, while `chat.composer.hint` says anything.
const HINT: f32 = 20.;
/// The row of snippet buttons above the composer, while `chat.snippets` lists any.
const SNIPPETS: f32 = 26.;

/// The hint line above the composer; none for an empty hint, which reserves nothing.
pub(super) fn hint_line(hint: &str) -> Option<gpui::Div> {
    (!hint.is_empty()).then(|| div().flex_none().h(px(HINT - 4.)).mt_1().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(hint.to_owned()))
}

/// The `chat.snippets` buttons above `agent`'s composer in `pane`, one line, the ones that do not fit
/// clipped; none for an empty list. A click inserts the snippet's text at the cursor and sends nothing.
/// Recorded as `snippet:<label>`.
pub(super) fn snippet_row(agent: &str, pane: &str, snippets: &[composer::Snippet], controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> Option<gpui::Div> {
    if snippets.is_empty() {
        return None;
    }
    let mut row = div().flex_none().h(px(SNIPPETS - 4.)).mt_1().flex().items_center().gap(px(6.)).overflow_hidden().child(recorded(agent, "snippets", controls));
    for (i, snippet) in snippets.iter().enumerate() {
        let (a, p, text) = (agent.to_owned(), pane.to_owned(), snippet.text.clone());
        row = row.child(div().id(gpui::ElementId::Name(format!("snippet-{agent}-{i}").into())).relative().flex_none().h(px(SNIPPETS - 4.)).flex().items_center().px_2().rounded(px(6.)).bg(rgb(crate::racks::SURFACE_RAISED))
            .text_xs().text_color(rgb(crate::racks::TEXT_PRIMARY)).whitespace_nowrap().cursor_pointer().tooltip(crate::tooltip::tip(&snippet.text))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.insert_snippet(&a, &p, &text, window, cx);
                cx.notify();
            }))
            .child(snippet.label.clone())
            .child(recorded(agent, &format!("snippet:{}", snippet.label), controls)));
    }
    Some(row)
}

pub(super) use wheel_views::composer::{ComposerFit, ROW_BUTTON, ROW_GAP};
/// The pane's 1 px border and `p_2` around the composer box.
const PANE_CHROME: f32 = 2. + 16.;
/// The room across the composer that is neither draft nor button: the pane's chrome and the box's.
const COMPOSER_CHROME: f32 = PANE_CHROME + wheel_views::composer::BOX_CHROME;
/// The button row's room that its extras cannot take: the chrome, then the +, the
/// settings button, the microphone and the round button, each with its gap.
pub(super) const BUTTON_ROW_CHROME: f32 = COMPOSER_CHROME + 4. * (ROW_BUTTON + ROW_GAP) + ROW_GAP;
/// The prompt above the composer that names the model before dictation downloads it: five lines
/// of `text_xs` and its padding, so the source and the folder show in a split pane.
pub(super) const DICTATION_PROMPT: f32 = 84.;

/// One row of the command list, and how many rows it shows at most before the rest wait for
/// the arrows (`SkillList`'s 150 pt).
const COMMAND_ROW: f32 = 20.;
const COMMAND_ROWS: usize = 7;

/// The list's height for `count` matching rows, zero while it is shut.
pub(super) fn command_list_height(count: usize) -> f32 {
    if count == 0 { 0. } else { count.min(COMMAND_ROWS) as f32 * COMMAND_ROW + 4. }
}

/// What a queued or unanswered message's line offers, for the row it sits under.
#[derive(Clone, Default, PartialEq)]
pub(super) struct QueueView {
    pub queued: Vec<u64>,
    pub unanswered: Option<u64>,
    pub sending_now: HashSet<u64>,
}
impl QueueView {
    /// Every turn a line is drawn for.
    pub fn turns(&self) -> impl Iterator<Item = u64> + '_ {
        self.queued.iter().copied().chain(self.unanswered).chain(self.sending_now.iter().copied())
    }
}

/// A request about an agent's messages waiting for wheeld's answer (`AppModel.agentReqs`): a
/// refusal shows under the composer, and a message being edited stays where it was.
pub(super) struct AgentReq {
    agent: String,
    /// A send that should run ahead of the turn once it is queued (Control-Return).
    now: bool,
    /// The turn an Edit or take-back asked wheeld to take back.
    editing: Option<u64>,
}

/// What a composer's draft, files and input are filed under: its pane, so they stay when the pane's
/// agent is replaced (an account switch, a view switch, a resumed conversation).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ComposerKey(String);

/// The pane each agent is or was in. Agent names are never reused, so a name kept by a request
/// still under way resolves to the same composer after its agent is replaced.
#[derive(Debug, Default)]
pub(super) struct ComposerKeys {
    panes: HashMap<String, String>,
    shown: HashMap<String, Shown>,
}

/// What an agent pane last showed.
#[derive(Debug)]
struct Shown {
    agent: String,
    conversation: Option<String>,
    /// It has been a terminal since.
    terminal: bool,
}

impl ComposerKeys {
    pub(super) fn of(&self, agent: &str) -> ComposerKey {
        ComposerKey(self.panes.get(agent).cloned().unwrap_or_else(|| agent.to_owned()))
    }

    /// Note which pane each agent is in; returns the composers whose uploads wheeld deleted: a new
    /// agent after a view switch or on another conversation. An account switch keeps both.
    pub(super) fn learn(&mut self, spaces: &[Space]) -> Vec<ComposerKey> {
        let mut deleted = vec![];
        for leaf in spaces.iter().flat_map(Space::all).filter(|l| l.mirror.is_none()) {
            if leaf.kind == "terminal" {
                if let Some(was) = self.shown.get_mut(&leaf.id) {
                    was.terminal = true;
                }
                continue;
            }
            let (true, Some(agent)) = (leaf.kind == "agent", &leaf.agent) else { continue };
            self.panes.insert(agent.clone(), leaf.id.clone());
            let now = Shown { agent: agent.clone(), conversation: leaf.visited.last().cloned(), terminal: false };
            if let Some(was) = self.shown.insert(leaf.id.clone(), now)
                && was.agent != *agent
                && (was.terminal || was.conversation.as_ref() != leaf.visited.last())
            {
                deleted.push(ComposerKey(leaf.id.clone()));
            }
        }
        deleted
    }
}

impl Client {
    /// The focused pane's agent and harness, when it is an agent pane or an AgentChat embed holds
    /// the keyboard.
    /// `focused_agent` while its pane draws a composer: voice mode puts the pill in the voiced
    /// pane's composer place and hides every other agent's, so no key reaches a draft not on screen.
    pub(super) fn typing_agent(&self) -> Option<(String, String)> {
        self.focused_agent().filter(|(a, _)| self.voice_slot(a) == crate::voice::Slot::Composer && !self.keyboard_target().is_some_and(|p| self.diagrams.lightbox.is_open(&p)))
    }

    pub(super) fn focused_agent(&self) -> Option<(String, String)> {
        let pane = self.keyboard_target()?;
        let leaf = match self.embedded_agent_leaf(&pane) {
            Some(leaf) => leaf,
            None => self.spaces.shown_pane(&pane).filter(|l| l.kind == "agent")?,
        };
        Some((leaf.agent.clone()?, leaf.harness.clone().unwrap_or_default()))
    }

    /// The commands `agent`'s composer offers (`composer::offered`).
    fn commands_for(&self, agent: &str, harness: &str) -> Vec<Command> {
        let skills: Vec<Command> = self.agents.iter().find(|a| a.name == harness).map(|a| a.skills.iter().map(|s| Command { name: s.name.clone(), description: s.description.clone() }).collect()).unwrap_or_default();
        composer::offered(harness, &skills, self.transcripts.get(agent).and_then(|t| t.commands.as_deref()))
    }

    /// The list `agent`'s draft opens: its rows (empty while shut), the highlighted one, and the
    /// harness's prefix.
    pub(super) fn command_matches(&self, agent: &str, harness: &str) -> (Vec<Command>, usize, Option<char>) {
        let draft = self.drafts.get(&self.keys.of(agent)).map(String::as_str).unwrap_or("");
        let prefix = composer::prefix(harness);
        let none = Picker::default();
        let picker = self.pickers.get(&self.keys.of(agent)).unwrap_or(&none);
        // The commands are gathered only for a draft that can open the list: this runs on every draw.
        let open = prefix.and_then(|p| composer::query(draft, p)).is_some();
        let rows = if open { picker.matches(draft, prefix, &self.commands_for(agent, harness)) } else { vec![] };
        let at = picker.highlighted(rows.len());
        (rows, at, prefix)
    }

    /// `agent`'s draft changed: the highlight and the arrows' choice start over.
    pub(super) fn draft_edited(&mut self, agent: &str) {
        if let Some(picker) = self.pickers.get_mut(&self.keys.of(agent)) {
            picker.edited();
        }
    }

    /// The client changes `agent`'s draft (a picked command, a restored message, a send, a debug
    /// request): `drafts` takes it now and the input takes it, caret at the end, when its
    /// composer is next drawn (`composer_input`).
    pub fn set_draft(&mut self, agent: &str, text: String) {
        // A message put back or quoted brings its links back as chips.
        // Only what is new: a link half typed elsewhere in the draft stays text.
        let added = crate::link_chips::inserted(self.drafts.get(&self.keys.of(agent)).map_or("", String::as_str), &text);
        let text = self.link_chips.collapse(&text, added).unwrap_or(text);
        self.drafts.insert(self.keys.of(agent), text);
        self.stale_inputs.insert(self.keys.of(agent));
        self.draft_edited(agent);
    }

    /// `agent`'s composer input, made on first use holding its draft, and given any text the
    /// client set since it was drawn last. An edit in it copies into `drafts`.
    pub(super) fn composer_input(&mut self, agent: &str, placeholder: &str, window: &mut Window, cx: &mut Context<Self>) -> gpui::Entity<InputState> {
        let draft = self.drafts.get(&self.keys.of(agent)).cloned().unwrap_or_default();
        let input = match self.inputs.get(&self.keys.of(agent)) {
            Some(input) => input.clone(),
            None => {
                let input = cx.new(|cx| InputState::new(window, cx).multi_line(true));
                let name = agent.to_owned();
                cx.subscribe_in(&input, window, move |this: &mut Self, input, event: &InputEvent, window, cx| {
                    if let InputEvent::Change = event {
                        let value = input.read(cx).value().to_string();
                        let old = this.drafts.get(&this.keys.of(&name)).cloned().unwrap_or_default();
                        if old != value {
                            let value = this.reshape_chips(input, &old, value, window, cx);
                            let ticks = |draft: &str| wheel_chat::marks::ticked_lines(draft.to_owned());
                            let ticked = ticks(&old) != ticks(&value);
                            this.drafts.insert(this.keys.of(&name), value);
                            this.draft_edited(&name);
                            this.redraw_composer(&this.keys.of(&name), ticked, cx);
                        }
                    }
                })
                .detach();
                self.inputs.insert(self.keys.of(agent), input.clone());
                self.stale_inputs.insert(self.keys.of(agent));
                // Load the speech model while the person reads, not after the first press.
                crate::speech::send(crate::speech::Cmd::DictationPrepare);
                input
            }
        };
        if self.composer_placeholders.get(&self.keys.of(agent)).map(String::as_str) != Some(placeholder) {
            self.composer_placeholders.insert(self.keys.of(agent), placeholder.to_owned());
            input.update(cx, |state, cx| state.set_placeholder(placeholder.to_owned(), window, cx));
        }
        self.load_draft_links(&draft, cx);
        let view = self.chip_view(agent, cx);
        input.update(cx, |state, _| state.set_chip_view(view));
        if self.stale_inputs.remove(&self.keys.of(agent)) && input.read(cx).value() != draft.as_str() {
            input.update(cx, |state, cx| {
                // Text goes in by `insert`, which leaves the caret after it.
                state.set_value("", window, cx);
                state.insert(draft.clone(), window, cx);
            });
        }
        self.upload_attachments(agent, cx);
        self.retitle(agent, &input, window, cx);
        input
    }

    /// A snippet button was clicked: its text goes in `agent`'s draft at the cursor, the keyboard
    /// goes to the pane, and nothing is sent.
    pub(super) fn insert_snippet(&mut self, agent: &str, pane: &str, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.press(format!("snippet {agent}"));
        self.focus_pane(pane);
        let Some(input) = self.inputs.get(&self.keys.of(agent)).cloned() else { return };
        // `insert` changes the text silently, so the draft is copied here, not by the input's Change.
        let value = input.update(cx, |state, cx| {
            state.insert(text.to_owned(), window, cx);
            state.value().to_string()
        });
        self.drafts.insert(self.keys.of(agent), value);
        self.draft_edited(agent);
    }

    /// The room above `agent`'s composer box: the hint line, the snippet row and the chips, each
    /// only while it shows.
    pub(super) fn above_composer_height(&self, agent: Option<&str>, width: f32) -> f32 {
        let Some(a) = agent else { return 0. };
        let look = self.composer_look_for(self.space_id.as_deref());
        chips_height(self.attachments.get(&self.keys.of(a)), width) + if look.hint.is_empty() { 0. } else { HINT } + if look.snippets.is_empty() { 0. } else { SNIPPETS }
    }

    /// The input that holds the keyboard, a composer's, a field's or the focused plugin pane's TextField's, if one does.
    pub fn focused_input(&self, window: &Window, cx: &App) -> Option<gpui::Entity<InputState>> {
        let plugin = self.plugin_field_input();
        self.inputs.values().chain(self.fields.values().map(|f| &f.input)).chain(plugin.as_ref()).find(|i| i.read(cx).focus_handle(cx).is_focused(window)).cloned()
    }

    /// The input the keyboard belongs in now: an open field's, else the focused plugin pane's TextField that the pane
    /// gave it to, else the composer's that
    /// `composer_agent` names.
    pub fn wanted_input(&self) -> Option<gpui::Entity<InputState>> {
        if self.paused() {
            // Fields over the panes (a name, the palette) still type; nothing inside a pane does.
            return self.keyboard_field();
        }
        self.keyboard_field().or_else(|| if self.typing_elsewhere() { None } else { self.plugin_field_input() })
            .or_else(|| (!self.typing_elsewhere()).then(|| self.settings_pane_input()).flatten())
            // A composer that is dictating draws no input: the keyboard stays on the pane.
            .or_else(|| self.composer_agent().filter(|a| self.dictating(a).is_none()).and_then(|a| self.inputs.get(&self.keys.of(&a)).cloned()))
            .or_else(|| (!self.typing_elsewhere()).then(|| self.files_input()).flatten())
    }

    /// The agent whose composer takes typed keys: the focused pane's, while nothing else that
    /// reads typed keys is open over it.
    pub fn composer_agent(&self) -> Option<String> {
        if self.typing_elsewhere() {
            return None;
        }
        self.typing_agent().map(|(agent, _)| agent)
    }

    /// Something over the panes reads typed keys: a name field, the palette, a card, a confirmation.
    pub(super) fn typing_elsewhere(&self) -> bool {
        self.name_edit.is_some() || self.rename.is_some() || self.command_palette.is_some()
            || self.procs.open.is_some() || self.conversations.open.is_some() || self.confirmation.is_some() || self.shortcuts_open
    }

    /// Move the keyboard as soon as a change to the client moves where it belongs: a key may
    /// arrive before the frame that draws the change.
    pub(super) fn follow_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.follows_focus, true) {
            return;
        }
        cx.observe_in(&cx.entity(), window, |this, _, window, cx| {
            if !this.parked {
                this.sync_focus(window, cx);
            }
        })
        .detach();
    }

    /// Put the keyboard where `wanted_input` says, else on the root.
    pub(super) fn sync_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // GPUI runs this client's `observe_in` and `defer_in` in whichever window last drew it, the
        // Settings window included, which places its own keyboard.
        if self.settings_handle() == Some(window.window_handle()) {
            return;
        }
        match self.wanted_input() {
            // The editor's find box takes the keyboard from the editor and keeps it until it closes.
            Some(input) if input.read(cx).search_holds_keyboard(window, cx) => {}
            Some(input) => {
                let handle = input.read(cx).focus_handle(cx);
                if !handle.is_focused(window) {
                    handle.focus(window, cx);
                }
            }
            None if !self.handle.is_focused(window) => window.focus(&self.handle, cx),
            None => {}
        }
    }

    /// `composer_fit` for the composer of `agent` in `pane`, `pane_w` wide.
    pub(super) fn composer_fit_for(&self, window: &Window, agent: Option<&str>, pane_w: f32) -> ComposerFit {
        // While dictating, the box is as tall as the words it shows.
        let shown = agent.and_then(|a| self.dictation_shown(a)).map(|(text, _)| text);
        let draft = shown.as_deref().or_else(|| agent.and_then(|a| self.drafts.get(&self.keys.of(a))).map(String::as_str)).unwrap_or("");
        // The refusal, else dictation's note: whichever the row draws beside the text.
        let error = agent.and_then(|a| self.composer_errors.get(&self.keys.of(a)).cloned().or_else(|| self.composer_note(a)));
        wheel_views::composer::composer_fit(window, draft, error.as_deref(), pane_w - PANE_CHROME, crate::racks::Hands::Pointer)
    }

    /// A key while the focused composer's list is open: Up and Down move the highlight, Tab takes
    /// it, Return (Control-Return too) takes it once the arrows chose, Esc shuts the list. False
    /// leaves the key to the rest, so a draft such as `/clear` typed out goes as typed.
    pub(super) fn picker_key(&mut self, e: &KeyDownEvent) -> bool {
        let k = &e.keystroke;
        if k.modifiers.platform || k.modifiers.alt || (k.modifiers.control && k.key != "enter") {
            return false;
        }
        let Some((agent, harness)) = self.typing_agent() else { return false };
        let (rows, at, prefix) = self.command_matches(&agent, &harness);
        let (true, Some(prefix)) = (!rows.is_empty(), prefix) else { return self.mention_key(&agent, e) };
        let draft = self.drafts.get(&self.keys.of(&agent)).cloned().unwrap_or_default();
        let picker = self.pickers.entry(self.keys.of(&agent)).or_default();
        match k.key.as_str() {
            "down" | "up" => picker.step(rows.len(), k.key == "down"),
            "escape" => picker.dismiss(&draft),
            "tab" | "enter" if k.key == "tab" || (!k.modifiers.shift && picker.chosen()) => {
                self.set_draft(&agent, composer::accepted(&draft, prefix, &rows[at]));
            }
            _ => return false,
        }
        true
    }

    /// A click on a row of `agent`'s list puts that command in the draft.
    fn pick_command(&mut self, agent: &str, harness: &str, name: &str) {
        let (rows, _, prefix) = self.command_matches(agent, harness);
        if let (Some(command), Some(prefix)) = (rows.iter().find(|c| c.name == name), prefix) {
            self.press(format!("command {name}"));
            let draft = self.drafts.get(&self.keys.of(agent)).cloned().unwrap_or_default();
            self.set_draft(agent, composer::accepted(&draft, prefix, command));
        }
    }

    /// Stop `agent`'s running turn; the draft stays in the box.
    pub(super) fn stop_turn(&mut self, agent: &str) {
        if self.paused() {
            return;
        }
        self.press(format!("stop {agent}"));
        self.restore_if_dropped(agent);
        self.send(&ClientMsg::AgentCancel { req: None, agent: agent.to_owned() });
    }

    /// A key in the focused composer that is about the turn and its queue, after a waiting
    /// request had its chance: Command-period stops a running turn (HANDOFF.md §7.3), as Esc
    /// and Control-C do; Esc or Up with nothing typed takes back the unanswered message first, and
    /// Control-Return while a turn runs sends the draft to go first.
    pub(super) fn queue_key(&mut self, e: &KeyDownEvent) -> bool {
        let k = &e.keystroke;
        if self.link != Link::Up {
            return false;
        }
        let Some((agent, _)) = self.typing_agent() else { return false };
        let busy = self.transcripts.get(&agent).is_some_and(Transcript::busy);
        if k.modifiers.platform && k.key == "." && !k.modifiers.control && !k.modifiers.alt && !k.modifiers.shift && !e.is_held && busy {
            self.stop_turn(&agent);
            return true;
        }
        if k.modifiers.platform || k.modifiers.alt {
            return false;
        }
        let empty = self.drafts.get(&self.keys.of(&agent)).is_none_or(|d| d.trim().is_empty());
        let plain = !k.modifiers.control && !k.modifiers.shift && !e.is_held;
        match k.key.as_str() {
            "escape" | "up" if plain && empty && self.take_back(&agent) => true,
            "escape" if plain && busy => {
                self.stop_turn(&agent);
                true
            }
            "c" if k.modifiers.control && !k.modifiers.shift && !e.is_held && busy => {
                self.stop_turn(&agent);
                true
            }
            "enter" if k.modifiers.control && busy => {
                if !empty || self.holds_attachments(&agent) {
                    self.send_draft(&agent, true);
                }
                true
            }
            _ => false,
        }
    }

    /// Send `agent`'s draft and empty it. `now` asks wheeld to run it once it is queued, ahead of
    /// the running turn (`AppModel.send(_:now:)`). With wheeld out of reach the draft stays.
    /// The attached files' paths go after the text in backticks (`composer::message`), so a
    /// message of attachments alone may go; a chip that failed holds it back until removed.
    pub(super) fn send_draft(&mut self, agent: &str, now: bool) {
        // The draft stays in the box: Enter during a restart sends nothing.
        // Words still being heard are not in the draft yet: a send now would leave them behind.
        if self.paused() || self.dictating(agent).is_some() {
            return;
        }
        let tray = self.attachments.get(&self.keys.of(agent));
        let paths = tray.map(Tray::paths).unwrap_or_default();
        let text = composer::message(&self.pane_chips.expand(&self.link_chips.expand(self.drafts.get(&self.keys.of(agent)).map(String::as_str).unwrap_or(""))), &paths);
        if text.is_empty() {
            return;
        }
        if !tray.is_none_or(Tray::ready) {
            self.composer_errors.insert(self.keys.of(agent), "A file could not be attached; remove it to send.".into());
            return;
        }
        if tray.is_some_and(Tray::uploading) {
            self.composer_errors.insert(self.keys.of(agent), "A file is still uploading; your message is still in the box.".into());
            return;
        }
        if self.link != Link::Up {
            self.composer_errors.insert(self.keys.of(agent), "Not connected to wheeld; your message is still in the box.".into());
            return;
        }
        self.set_draft(agent, String::new());
        if let Some(tray) = self.attachments.get_mut(&self.keys.of(agent)) {
            tray.sent();
        }
        self.log(format!("send to {agent}, {} chars, {} attachments", text.chars().count(), paths.len()));
        // Sending is going back to the conversation's end: the person wants to see what they sent
        // and what comes back, wherever they had scrolled.
        self.follow_end(agent);
        let req = self.agent_req(agent, now, None);
        self.send(&ClientMsg::AgentSend { req: Some(req), agent: agent.to_owned(), text });
    }

    /// Send what the person said as a message of its own: the draft and its files stay as they are.
    /// Returns the request wheeld will answer, or None when nothing was sent.
    pub(super) fn send_spoken(&mut self, agent: &str, text: String) -> Option<u64> {
        if self.paused() || self.link != Link::Up {
            self.composer_errors.insert(self.keys.of(agent), "Not connected to wheeld.".into());
            return None;
        }
        self.follow_end(agent);
        let req = self.agent_req(agent, false, None);
        self.send(&ClientMsg::AgentSend { req: Some(req), agent: agent.to_owned(), text });
        Some(req)
    }

    /// A request id for an op on `agent`'s messages, kept until wheeld answers it.
    pub(super) fn agent_req(&mut self, agent: &str, now: bool, editing: Option<u64>) -> u64 {
        self.composer_errors.remove(&self.keys.of(agent));
        let req = self.req();
        self.agent_reqs.insert(req, AgentReq { agent: agent.to_owned(), now, editing });
        req
    }

    /// wheeld answered `req`: an `ok`, `agent_queued`, or a refusal (`refused`, shown under the
    /// composer; a message being edited stays in place).
    pub(super) fn on_agent_answer(&mut self, req: u64, refused: Option<&str>) {
        self.voice_answered(req, refused);
        let Some(r) = self.agent_reqs.remove(&req) else { return };
        if let Some(why) = refused {
            if let Some(turn) = r.editing {
                self.editing.remove(&(r.agent.clone(), turn));
            }
            self.composer_errors.insert(self.keys.of(&r.agent), why.to_owned());
        }
    }

    /// wheeld queued a message as `turn`: one sent with Control-Return goes first now.
    pub(super) fn on_queued(&mut self, req: u64, agent: &str, turn: u64) {
        if self.agent_reqs.get(&req).is_some_and(|r| r.now) {
            self.send_now(agent, turn);
        }
        self.on_agent_answer(req, None);
    }

    /// Esc or Up in an empty composer: take back the message the agent has not answered
    /// (`composer::take_back_target`). False when there is none, so the key does what it did.
    fn take_back(&mut self, agent: &str) -> bool {
        let Some(t) = self.transcripts.get(agent) else { return false };
        let Some(turn) = composer::take_back_target(t.unanswered_turn(), t.busy(), t.queued_turns()) else { return false };
        if self.editing.contains_key(&(agent.to_owned(), turn)) || t.user_text(turn).is_none() {
            return false;
        }
        self.edit_message(agent, turn);
        true
    }

    /// Take a message back to rewrite it: its text goes to the draft on the `retract` event, so a
    /// message the agent answered first is never doubled there.
    fn edit_message(&mut self, agent: &str, turn: u64) {
        let Some(text) = self.transcripts.get(agent).and_then(|t| t.user_text(turn)).map(str::to_owned) else { return };
        self.press(format!("edit {agent} {turn}"));
        self.editing.insert((agent.to_owned(), turn), text);
        let req = self.agent_req(agent, false, Some(turn));
        self.send(&ClientMsg::AgentUnsend { req: Some(req), agent: agent.to_owned(), turn });
    }

    /// Before interrupting `agent`'s turn: an agent that had not taken its message in yet drops
    /// it, and wheeld's `retract` then puts the text back in the draft.
    fn restore_if_dropped(&mut self, agent: &str) {
        let Some((turn, text)) = self.transcripts.get(agent).and_then(Transcript::last_started_message) else { return };
        let text = text.to_owned();
        self.editing.insert((agent.to_owned(), turn), text);
    }

    /// A `retract` for `turn` of `agent`: a message being edited comes back into the draft, and
    /// the keyboard goes to the pane showing that agent.
    pub(super) fn on_retract(&mut self, agent: &str, turn: u64) {
        self.sending_now.remove(&(agent.to_owned(), turn));
        let Some(text) = self.editing.remove(&(agent.to_owned(), turn)) else { return };
        let restored = composer::restored(self.drafts.get(&self.keys.of(agent)).map(String::as_str).unwrap_or(""), &text);
        self.set_draft(agent, restored);
        let pane = self.scene().0.into_iter().find(|p| p.leaf.kind == "agent" && p.leaf.agent.as_deref() == Some(agent)).map(|p| p.leaf.id);
        if let Some(pane) = pane {
            self.jump_to(&pane);
        }
    }

    pub(super) fn remove_queued(&mut self, agent: &str, turn: u64) {
        self.press(format!("remove {agent} {turn}"));
        let req = self.agent_req(agent, false, None);
        self.send(&ClientMsg::AgentUnsend { req: Some(req), agent: agent.to_owned(), turn });
    }

    /// Run a queued message now: the running turn is interrupted and it goes first.
    fn send_now(&mut self, agent: &str, turn: u64) {
        self.press(format!("send now {agent} {turn}"));
        self.restore_if_dropped(agent);
        self.sending_now.insert((agent.to_owned(), turn));
        let req = self.agent_req(agent, false, None);
        self.send(&ClientMsg::AgentSendNow { req: Some(req), agent: agent.to_owned(), turn });
    }

    fn clear_queue(&mut self, agent: &str) {
        self.press(format!("clear queue {agent}"));
        let req = self.agent_req(agent, false, None);
        self.send(&ClientMsg::AgentClearQueue { req: Some(req), agent: agent.to_owned() });
    }

    /// The queued turns of `agent` asked to run now, in turn order.
    fn sending_now_for(&self, agent: &str) -> Vec<u64> {
        let mut turns: Vec<u64> = self.sending_now.iter().filter(|(a, _)| a == agent).map(|(_, turn)| *turn).collect();
        turns.sort_unstable();
        turns
    }

    /// What `agent_pane` needs to draw the queue's lines for `agent`. A turn marked sending now
    /// stays marked only while it is still queued.
    pub(super) fn queue_view(&mut self, agent: &str) -> QueueView {
        let Some(t) = self.transcripts.get(agent) else { return QueueView::default() };
        let queued = t.queued_turns().to_vec();
        self.sending_now.retain(|(a, turn)| a != agent || queued.contains(turn));
        QueueView { sending_now: self.sending_now_for(agent).into_iter().collect(), unanswered: t.unanswered_turn(), queued }
    }

    /// What `/state` says about `agent`'s composer: the list's rows and highlight, the queue, and
    /// wheeld's last refusal.
    pub fn composer_json(&self, agent: &str, harness: &str) -> Value {
        let (rows, at, prefix) = self.command_matches(agent, harness);
        let t = self.transcripts.get(agent);
        json!({
            "prefix": prefix.map(String::from),
            "offered": self.commands_for(agent, harness).iter().map(|c| c.name.clone()).collect::<Vec<_>>(),
            "listed": rows.iter().map(|c| c.name.clone()).collect::<Vec<_>>(),
            "highlighted": (!rows.is_empty()).then_some(at),
            "mention": self.mention_matches(agent).map(|(rows, at)| json!({"listed": rows.iter().map(|c| format!("{}/{}", c.server_id, c.pane)).collect::<Vec<_>>(), "highlighted": (!rows.is_empty()).then_some(at)})),
            "chips": self.drafts.get(&self.keys.of(agent)).map(|d| self.pane_chips.sent(d)).unwrap_or_default(),
            "queued": t.map(|t| t.queued_turns().to_vec()).unwrap_or_default(),
            "unanswered": t.and_then(Transcript::unanswered_turn),
            "sending_now": self.sending_now_for(agent),
            "error": self.composer_errors.get(&self.keys.of(agent)),
            "attachments": self.attachments.get(&self.keys.of(agent)).map(|t| t.items().iter().map(|i| json!({"id": i.id, "name": i.name, "detail": i.detail, "path": i.path, "image": i.thumbnail.is_some(), "failed": i.failed})).collect::<Vec<_>>()).unwrap_or_default(),
        })
    }

    /// Whether `agent`'s composer holds a file for its next message.
    pub(super) fn holds_attachments(&self, agent: &str) -> bool {
        self.attachments.get(&self.keys.of(agent)).is_some_and(|t| !t.is_empty())
    }

    /// Changes the files a drag holds over a drop target, telling a plugin `dropDestination` the drag entered or left it.
    pub(super) fn set_file_drag(&mut self, held: Option<(String, Vec<PathBuf>)>, cx: &mut Context<Self>) {
        let (was, now) = (self.file_drag.as_ref().map(|(k, _)| k.clone()), held.as_ref().map(|(k, _)| k.clone()));
        self.file_drag = held;
        if was != now {
            if let Some(old) = was.filter(|k| k.starts_with("plugin:")) {
                self.plugin_drop_targeted(&old, false, cx);
            }
            if let Some(new) = now.filter(|k| k.starts_with("plugin:")) {
                self.plugin_drop_targeted(&new, true, cx);
            }
        }
    }

    /// Attach files and folders to `agent`'s next message, where they are.
    pub fn attach_paths(&mut self, agent: &str, paths: &[PathBuf], cx: &mut Context<Self>) {
        let tray = self.attachments.entry(self.keys.of(agent)).or_default();
        for path in paths {
            tray.add_file(path);
        }
        self.composer_errors.remove(&self.keys.of(agent));
        self.log_local(format!("attach {} to {agent}", paths.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy()).collect::<Vec<_>>().join(", ")));
        self.upload_attachments(agent, cx);
    }

    /// Send each chip's file to the machine `agent` runs on, so the path its message carries is one
    /// the agent can read: wheeld stores it under the pane's uploads and answers with that path.
    /// Nothing goes when the agent runs on this Mac, where the file already is.
    fn upload_attachments(&mut self, agent: &str, cx: &mut Context<Self>) {
        if self.endpoint.remote.is_none() {
            return;
        }
        let Some(pane) = self.agent_pane_id(agent) else { return };
        let Some(tray) = self.attachments.get_mut(&self.keys.of(agent)) else { return };
        for (id, path, name) in tray.unsent() {
            tray.upload_started(id);
            let (endpoint, target) = (self.endpoint.clone(), format!("/uploads/{pane}/{}", wheel_proto::hosts::query_value(&name)));
            let (done, answer) = futures::channel::oneshot::channel();
            let limit = self.settings.upload_limit();
            std::thread::spawn(move || done.send(composer::upload(&endpoint, &path, target, limit)));
            let agent = agent.to_owned();
            cx.spawn(async move |this, cx| {
                let Ok(answer) = answer.await else { return };
                let _ = this.update(cx, |this, cx| {
                    if let Err(why) = &answer {
                        this.log(format!("upload {name} to {agent}: {why}"));
                    }
                    let Some(tray) = this.attachments.get_mut(&this.keys.of(&agent)) else { return };
                    match answer {
                        Ok(stored) => tray.upload_done(id, stored),
                        Err(why) => tray.upload_failed(id, why),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn remove_attachment(&mut self, agent: &str, id: u64) {
        self.press(format!("remove attachment {agent} {id}"));
        if let Some(tray) = self.attachments.get_mut(&self.keys.of(agent)) {
            tray.remove(id);
        }
        self.composer_errors.remove(&self.keys.of(agent));
    }

    /// ⌘V in `agent`'s composer (`AppModel.pasteAttachments`): files on the pasteboard become
    /// chips and an image with no text becomes a PNG chip. True when it attached; text is
    /// the input's to paste.
    pub(super) fn attach_pasted(&mut self, agent: &str, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard() else { return false };
        let mut paths = vec![];
        let mut image = None;
        for entry in item.entries() {
            match entry {
                gpui::ClipboardEntry::ExternalPaths(p) => paths.extend(p.paths().iter().cloned()),
                gpui::ClipboardEntry::Image(i) if image.is_none() => image = Some(i.bytes.clone()),
                _ => {}
            }
        }
        if !paths.is_empty() {
            self.attach_paths(agent, &paths, cx);
            true
        } else if item.text().is_some() {
            false
        } else if let Some(bytes) = image {
            let tray = self.attachments.entry(self.keys.of(agent)).or_default();
            tray.add_image(&bytes, &composer::attachments_folder(), &composer::stamp_now());
            self.composer_errors.remove(&self.keys.of(agent));
            self.log(format!("attach a pasted image to {agent}: {} bytes", bytes.len()));
            self.upload_attachments(agent, cx);
            true
        } else {
            false
        }
    }

    /// The + menu's Add files…: the Mac's file picker, directories and several files allowed;
    /// what it returns attaches to `agent`'s next message.
    pub(super) fn pick_files(&mut self, agent: &str, cx: &mut Context<Self>) {
        self.press(format!("attach {agent}"));
        let chosen = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: true, multiple: true, prompt: None });
        let agent = agent.to_owned();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await {
                let _ = this.update(cx, |c, cx| {
                    c.attach_paths(&agent, &paths, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// What `agent`'s + menu offers: Clear chat only where its harness starts over on `/clear`.
    pub(super) fn plus_items(&self, agent: &str) -> Vec<PlusAction> {
        let harness = self.spaces.showing(agent).next().and_then(|l| l.harness.clone());
        composer::plus_items(composer::can_clear(harness.as_deref()))
    }

    /// Run one + menu item for `agent`, closing the menu.
    pub(super) fn run_plus(&mut self, agent: &str, action: PlusAction, cx: &mut Context<Self>) {
        if self.paused() {
            return;
        }
        self.menu = None;
        self.press(format!("plus {agent} {}", action.id()));
        match action {
            PlusAction::AddFiles => self.pick_files(agent, cx),
            // Asked first, as the phone's AttachMenu asks: the conversation cannot be taken back here.
            PlusAction::Clear => self.confirm("Clear this chat?", "The agent starts a new conversation.".into(), "Clear Chat".into(), Pending::ClearChat(agent.to_owned())),
        }
    }

    /// Start `agent`'s conversation over (the phone's `clearChat`): `/clear` goes out as a
    /// message, leaving the draft and its attachments in the box.
    pub(super) fn clear_chat(&mut self, agent: &str) {
        if self.link != Link::Up {
            self.composer_errors.insert(self.keys.of(agent), "Not connected to wheeld; the chat was not cleared.".into());
            return;
        }
        self.log(format!("clear chat {agent}"));
        self.follow_end(agent);
        let req = self.agent_req(agent, false, None);
        self.send(&ClientMsg::AgentSend { req: Some(req), agent: agent.to_owned(), text: "/clear".into() });
    }
}

/// The id `Client::menu` holds while an agent's + menu is open, beside the config options' ids.
pub(super) const PLUS_MENU: &str = "+";

/// The settings popover's least width, which holds Claude's five modes in one row.
const SETTINGS_W: f32 = 420.;

/// The id `Client::menu` holds while an agent's settings popover is open.
pub(super) const SETTINGS_MENU: &str = "settings";

/// The settings button after the model chip, and its popover while `open`: one row per control the
/// agent offers besides the model (`options`), drawn as `footer::widget` says. The button is drawn
/// for every agent, so the row is the same for all of them; an agent with nothing to set says so.
#[allow(clippy::too_many_arguments)] // one call site; each argument is a distinct input of the button
pub(super) fn settings_button(agent: &str, open: bool, options: &[&wheel_proto::ConfigOption], busy: bool, icon: Option<gpui::AnyElement>, lock: &dyn Fn() -> Option<gpui::AnyElement>, controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> gpui::Stateful<gpui::Div> {
    let a = agent.to_owned();
    let mut button = div().id(gpui::ElementId::Name(format!("settings-{agent}").into())).tooltip(crate::tooltip::tip("Settings"))
        .relative().flex_none().w(px(ROW_BUTTON)).h(px(ROW_BUTTON)).flex().items_center().justify_center().cursor_pointer().rounded_full()
        .bg(rgb(if open { crate::racks::MENU_SELECTED } else { crate::racks::SURFACE_RAISED })).text_color(rgb(crate::racks::TEXT_PRIMARY))
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
            // The pane under the button closes any menu on a press; this press is the button's.
            cx.stop_propagation();
            this.press(format!("settings {a}"));
            this.toggle_menu(&a, SETTINGS_MENU);
            cx.notify();
        }))
        .child(icon.unwrap_or_else(|| div().child("⚙").into_any_element()))
        .child(recorded(agent, SETTINGS_MENU, controls));
    if open {
        let mut panel = div().relative().flex().flex_col().min_w(px(SETTINGS_W)).rounded(px(12.)).bg(rgba(crate::racks::MENU_BG_RGBA)).border_1().border_color(rgb(crate::racks::MENU_BORDER)).px_3().py_1().text_xs().text_color(rgb(crate::racks::TEXT_PRIMARY))
            // Recorded as `menu:settings`, so the pane host's overlay lets it over a card's page view, as a config menu is.
            .child(recorded(agent, &format!("menu:{SETTINGS_MENU}"), controls))
            // A press inside the panel that no control takes leaves it open.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if options.is_empty() {
            panel = panel.child(div().py_3().text_color(rgb(crate::racks::TEXT_SECONDARY)).child("This agent has no settings besides its model."));
        }
        for option in options {
            let choices = footer::control_choices(option);
            let current = footer::control_current(option);
            let widget = footer::widget(option);
            let locked = footer::locked(option, busy);
            let body = match widget {
                footer::Widget::Locked => div().flex().flex_1().items_center().gap_1().text_color(rgb(crate::racks::TEXT_TERTIARY)).children(lock()).child(footer::control_text(option)),
                footer::Widget::Slider => slider(agent, option, &choices, &current, locked, controls, cx),
                footer::Widget::Segments => segments(agent, option, &choices, &current, locked, controls, cx),
            };
            panel = panel.child(div().relative().flex().items_center().gap_3().min_h(px(40.)).py_1()
                .child(div().flex_none().w(px(76.)).text_color(rgb(crate::racks::TEXT_SECONDARY)).child(option.name.clone()))
                .child(body)
                .child(recorded(agent, &format!("setting:{}", option.id), controls)));
        }
        button = button.child(div().absolute().top_0().left_0().child(deferred(anchored().anchor(Anchor::BottomLeft).snap_to_window().child(panel))));
    }
    button
}

/// One segment's press: pick `value` of `option` and keep the popover open.
fn pick_listener(agent: &str, option: &str, value: &str, locked: bool, cx: &mut Context<Client>) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    let (agent, option, value) = (agent.to_owned(), option.to_owned(), value.to_owned());
    let listener = cx.listener(move |this, _: &MouseDownEvent, _, cx| {
        cx.stop_propagation();
        if !locked {
            this.pick_setting(&agent, &option, &value);
        }
        cx.notify();
    });
    move |event, window, cx| listener(event, window, cx)
}

/// A few choices side by side, the current one filled.
fn segments(agent: &str, option: &wheel_proto::ConfigOption, choices: &[(String, String)], current: &str, locked: bool, controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> gpui::Div {
    let mut row = div().flex().flex_1().gap_px().p(px(2.)).rounded(px(8.)).bg(rgb(crate::racks::PANE_BG));
    for (value, name) in choices {
        let on = value == current;
        row = row.child(div().id(gpui::ElementId::Name(format!("setting-{agent}-{}-{value}", option.id).into())).relative().flex_auto().flex().justify_center().whitespace_nowrap().px_2().py_1().rounded(px(6.))
            .when(on, |d| d.bg(rgb(crate::racks::SURFACE_RAISED)).text_color(rgb(crate::racks::TEXT_PRIMARY)))
            .when(!on, |d| d.text_color(rgb(crate::racks::TEXT_SECONDARY)))
            .when(!locked, |d| d.cursor_pointer())
            .on_mouse_down(MouseButton::Left, pick_listener(agent, &option.id, value, locked, cx))
            .child(name.clone())
            .child(recorded(agent, &format!("{}:{value}", option.id), controls)));
    }
    row
}

/// Ordered levels on a track, one stop each, filled up to the current one.
fn slider(agent: &str, option: &wheel_proto::ConfigOption, choices: &[(String, String)], current: &str, locked: bool, controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> gpui::Div {
    let n = choices.len().max(2) as f32;
    let at = choices.iter().position(|(v, _)| v == current).unwrap_or(0) as f32;
    // The track runs from the first stop's centre to the last's: half a column in from each side.
    let track = div().absolute().top(px(5.)).left(gpui::relative(0.5 / n)).right(gpui::relative(0.5 / n)).h(px(4.)).rounded_full().bg(rgb(crate::racks::SURFACE_RAISED))
        .child(div().h_full().w(gpui::relative(at / (n - 1.))).rounded_full().bg(rgb(crate::racks::ACCENT)));
    let mut stops = div().relative().flex().flex_1().child(track);
    for (value, name) in choices {
        let on = value == current;
        stops = stops.child(div().id(gpui::ElementId::Name(format!("setting-{agent}-{}-{value}", option.id).into())).relative().flex_1().flex().flex_col().items_center().gap_1()
            .when(!locked, |d| d.cursor_pointer())
            .on_mouse_down(MouseButton::Left, pick_listener(agent, &option.id, value, locked, cx))
            .child(div().w(px(14.)).h(px(14.)).rounded_full().border_2().border_color(rgb(crate::racks::PANE_BG)).bg(rgb(if on { crate::racks::TEXT_PRIMARY } else { crate::racks::SURFACE_RAISED })))
            .child(div().text_size(rems(10. / 16.)).text_color(rgb(if on { crate::racks::TEXT_PRIMARY } else { crate::racks::TEXT_TERTIARY })).child(name.clone()))
            .child(recorded(agent, &format!("{}:{value}", option.id), controls)));
    }
    stops
}

/// The composer and its chips as one drop target: files dropped there attach to `agent`'s next
/// message, and the box is outlined (`over`) while they are held over it. GPUI's own `on_drop`
/// and `drag_over` go by hover, which GPUI turns off after a key press, and a drag from Finder
/// sends no mouse move: the drop is found by where the pointer is instead. The drag's moves name
/// the files (`Client::file_drag`), and the release over the box's hitbox attaches them.
/// `key` names the target in `file_drag` (an agent id, or `term:<pane>`); `on_drop` takes the files.
pub(super) fn drop_target(agent: Option<&str>, over: bool, on_drop: fn(&mut Client, &str, &[PathBuf], (f32, f32), &mut Context<Client>), el: gpui::Div, cx: &mut Context<Client>) -> gpui::Div {
    let Some(agent) = agent.map(str::to_owned) else { return el };
    let (moved, released, weak) = (agent.clone(), agent, cx.entity().downgrade());
    el.relative()
        .on_drag_move::<ExternalPaths>(cx.listener(move |this, e: &gpui::DragMoveEvent<ExternalPaths>, _, cx| {
            let held = e.bounds.contains(&e.event.position).then(|| (moved.clone(), e.drag(cx).paths().to_vec()));
            let was_here = this.file_drag.as_ref().is_some_and(|(a, _)| *a == moved);
            if (held.is_some() || was_here) && this.file_drag != held {
                this.set_file_drag(held, cx);
                cx.notify();
            }
        }))
        .child(canvas(|bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal), move |_, hitbox, window, _| {
            let (agent, weak) = (released.clone(), weak.clone());
            window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                if phase != gpui::DispatchPhase::Bubble || !cx.has_active_drag() || !hitbox.should_handle_scroll(window) {
                    return;
                }
                let at = (f32::from(e.position.x - hitbox.bounds.origin.x), f32::from(e.position.y - hitbox.bounds.origin.y));
                let Some(client) = weak.upgrade() else { return };
                let dropped = client.update(cx, |c, cx| {
                    let Some((_, paths)) = c.file_drag.take_if(|(a, _)| *a == agent) else { return false };
                    on_drop(c, &agent, &paths, at, cx);
                    cx.notify();
                    true
                });
                if dropped {
                    cx.stop_active_drag(window);
                    cx.stop_propagation();
                }
            });
        }).absolute().top_0().left_0().size_full())
        // Over everything else and never part of the layout, so the composer stays where it is.
        .when(over, |d| d.child(div().absolute().top_0().left_0().size_full().border_1().border_color(rgb(crate::racks::ACCENT)).rounded_sm()))
}

/// The + at the start of the composer row (the phone's `AttachMenu`, design §8.6 K1), `icon`
/// the SF Symbol the pane host drew ("+" until it has). A press opens its menu above it, `items` in
/// order with the row `at` lit for the arrow keys.
#[allow(clippy::too_many_arguments)]
pub(super) fn plus_button(agent: &str, open: bool, at: usize, items: &[PlusAction], icon: Option<gpui::AnyElement>, controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> gpui::Stateful<gpui::Div> {
    let a = agent.to_owned();
    let mut button = div().id(gpui::ElementId::Name(format!("plus-{agent}").into())).tooltip(crate::tooltip::tip("Add files and more"))
        .relative().flex_none().w(px(ROW_BUTTON)).h(px(ROW_BUTTON)).flex().items_center().justify_center().cursor_pointer().rounded_full().bg(rgb(crate::racks::SURFACE_RAISED)).text_color(rgb(crate::racks::TEXT_PRIMARY))
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
            // The pane under the button closes any menu on a press; this press is the button's.
            cx.stop_propagation();
            this.press(format!("plus {a}"));
            this.toggle_menu(&a, PLUS_MENU);
            cx.notify();
        }))
        .child(icon.unwrap_or_else(|| div().child("+").into_any_element()))
        .child(recorded(agent, "plus", controls));
    if open {
        // Recorded as `menu:+`, so the pane host's overlay lets it over a card's page view, as a config menu is.
        let mut list = div().relative().flex().flex_col().min_w(px(140.)).rounded(px(10.)).bg(rgba(crate::racks::MENU_BG_RGBA)).border_1().border_color(rgb(crate::racks::MENU_BORDER)).py_1().text_xs().text_color(rgb(crate::racks::TEXT_PRIMARY))
            .child(recorded(agent, &format!("menu:{PLUS_MENU}"), controls));
        for (row, action) in items.iter().copied().enumerate() {
            let a = agent.to_owned();
            let mut entry = div().relative().px_2().py_1().cursor_pointer().flex().gap_2().whitespace_nowrap();
            if row == at {
                entry = entry.bg(rgb(crate::racks::MENU_SELECTED));
            }
            list = list.child(entry
                .child(action.title())
                .child(recorded(agent, &format!("plus:{}", action.id()), controls))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.run_plus(&a, action, cx);
                    cx.notify();
                })));
        }
        // Out of the button's flex layout, so the menu's bottom-left corner sits at the button's top-left.
        button = button.child(div().absolute().top_0().left_0().child(deferred(anchored().anchor(Anchor::BottomLeft).snap_to_window().child(list))));
    }
    button
}

/// The microphone before the round button: it starts dictating into `agent`'s draft and, while
/// that records, stops and transcribes. Dimmed while the model downloads or the recording is
/// transcribed, and while voice mode (`voicing`) has the microphone. `icon` is the SF Symbol drawn for the state.
pub(super) fn mic_button(agent: &str, d: &crate::dictation::Dictation, voicing: bool, icon: Option<gpui::AnyElement>, controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> gpui::Stateful<gpui::Div> {
    let recording = d.recording_for(agent);
    let busy = d.busy_for(agent) || (voicing && !recording);
    let a = agent.to_owned();
    let tip = if recording { "Stop dictating and put the text in the message" } else if voicing { "Dictate: end voice mode first" } else { "Dictate: speak, then press again" };
    div().id(gpui::ElementId::Name(format!("dictate-{agent}").into())).tooltip(crate::tooltip::tip(tip))
        .relative().flex_none().w(px(ROW_BUTTON)).h(px(ROW_BUTTON)).flex().items_center().justify_center().rounded_full().bg(rgb(if recording { crate::racks::STOPPED } else { crate::racks::SURFACE_RAISED }))
        .when(!busy, |d| d.cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
            this.toggle_dictation(&a);
            cx.stop_propagation();
            cx.notify();
        })))
        .when(busy, |d| d.opacity(0.4))
        .child(icon.unwrap_or_else(|| div().text_xs().child(if recording { "■" } else { "mic" }).into_any_element()))
        .child(recorded(agent, "dictate", controls))
}

/// The symbol and colour the microphone draws for `agent`: a stop on red while it records.
pub(super) fn mic_symbol(d: &crate::dictation::Dictation, agent: &str) -> (&'static str, u32) {
    if d.recording_for(agent) { ("stop.fill", crate::racks::ON_ACCENT) } else { ("mic", crate::racks::TEXT_PRIMARY) }
}

/// The prompt's height above `agent`'s composer: there while it asks or downloads.
pub(super) fn dictation_prompt_height(d: &crate::dictation::Dictation, agent: Option<&str>) -> f32 {
    // With the `mt_1` above it, as `command_list_height` counts its own.
    if agent.is_some_and(|a| d.prompt_for(a)) { DICTATION_PROMPT + 4. } else { 0. }
}

/// What the model download fetches, how big, where from and where it is kept, with Download and
/// Cancel (ADR-0013): shown above the composer the first time the microphone is pressed with no
/// model on the Mac. While it downloads, its progress and Cancel.
pub(super) fn dictation_prompt(agent: &str, d: &crate::dictation::Dictation, controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> gpui::Div {
    let button = |label: &'static str, id: &'static str, run: fn(&mut Client), cx: &mut Context<Client>| {
        div().id(gpui::ElementId::Name(format!("dictation-{id}-{agent}").into())).relative().px_2().rounded_sm().cursor_pointer().bg(rgb(crate::racks::SURFACE_RAISED)).text_color(rgb(crate::racks::TEXT_PRIMARY))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                run(this);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(label)
            .child(recorded(agent, &format!("dictation {id}"), controls))
    };
    let text = match d.phase {
        crate::dictation::Phase::Downloading(p) => format!("Downloading {}, {}%", d.needs.iter().map(|m| format!("{} ({})", m.name, m.size())).collect::<Vec<_>>().join(" and "), (p * 100.).floor() as u32),
        _ => crate::dictation::prompt(&d.needs, &crate::speech_models::root()),
    };
    let asking = d.phase == crate::dictation::Phase::Asking;
    div().flex_none().h(px(DICTATION_PROMPT)).mt_1().px_2().py_1().rounded_sm().bg(rgb(crate::racks::SURFACE_CARD)).border_1().border_color(rgb(crate::racks::LINE_HAIRLINE))
        .flex().gap_2().text_xs().text_color(rgb(crate::racks::TEXT_PRIMARY)).overflow_hidden()
        // The text wraps beside the buttons, so however long the folder is it never pushes them out of the box.
        .child(div().flex_1().min_w_0().h_full().overflow_hidden().child(text))
        .child(div().flex_none().flex().flex_col().gap_1()
            .when(asking, |b| b.child(button("Download", "download", Client::download_dictation_model, cx)))
            .child(button("Cancel", "cancel", Client::cancel_dictation, cx)))
}

/// The round button at the end of the composer row (wheel-eg4e.19.31): Stop while the agent
/// works (as Esc and Control-C do), Send with a draft or files, voice mode with nothing typed, a
/// dimmed Send when wheeld lacks voice mode's ops. Recorded as `stop`, `send` or `voice`.
pub(super) fn right_button(agent: &str, pane: &str, state: crate::composer::RightButton, icon: Option<gpui::AnyElement>, controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> gpui::Stateful<gpui::Div> {
    use crate::composer::RightButton::*;
    let name = match state {
        Stop => "stop",
        Voice => "voice",
        Send | Idle => "send",
    };
    let (a, p, weak) = (agent.to_owned(), pane.to_owned(), cx.entity().downgrade());
    let press: wheel_views::chat::Press = Rc::new(move |_, cx| {
        let _ = weak.update(cx, |this, cx| {
            match state {
                Stop => this.stop_turn(&a),
                Send => this.send_draft(&a, false),
                Voice => this.open_voice(&a, &p),
                Idle => {}
            }
            cx.notify();
        });
    });
    wheel_views::composer::round_button(agent, state, icon, crate::racks::Hands::Pointer, press).child(recorded(agent, name, controls))
}

pub(super) use wheel_views::composer::round_symbol as right_symbol;

/// The tray above the composer's text (`AttachmentChips`): each picture as a square with its
/// name and size on hover, each other file as a chip with its name, size, Folder or why it failed
/// (red), and × to take it out. The row wraps, and scrolls past `TRAY_ROWS` rows.
pub(super) fn attachment_chips(agent: &str, tray: &Tray, width: f32, doc: impl Fn() -> Option<gpui::AnyElement>, controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> gpui::Stateful<gpui::Div> {
    let mut row = div().id(gpui::ElementId::Name(format!("tray-{agent}").into())).flex_none().h(px(chips_height(Some(tray), width) - 4.)).mt_1().flex().flex_wrap().content_start().items_start().gap(px(GAP)).overflow_y_scroll().child(recorded(agent, "chips", controls));
    for item in tray.items() {
        let (a, id) = (agent.to_owned(), item.id);
        let size = if pictured(item) { THUMB } else { 32. };
        let thumb = div().flex_none().w(px(size)).h(px(size)).rounded(px(if pictured(item) { 10. } else { 6. })).overflow_hidden().bg(rgb(crate::racks::SURFACE_RAISED)).flex().items_center().justify_center();
        let thumb = if let Some(png) = &item.thumbnail {
            thumb.child(img(std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png.clone()))).size_full().rounded(px(if pictured(item) { 10. } else { 6. })).object_fit(gpui::ObjectFit::Cover))
        } else {
            thumb.children(doc())
        };
        let remove = div().relative().flex_none().cursor_pointer().text_xs().child("✕")
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                this.remove_attachment(&a, id);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(recorded(agent, &format!("attachment:remove:{}", item.name), controls));
        if pictured(item) {
            row = row.child(div().id(gpui::ElementId::Name(format!("attachment-{agent}-{id}").into())).relative().flex_none()
                .tooltip(crate::tooltip::tip(&format!("{}\n{}", item.name, item.detail)))
                // Dimmed while the file is on its way to the agent's machine.
                .child(thumb.when(item.uploading, |d| d.opacity(0.4)))
                .child(div().absolute().top(px(3.)).right(px(3.)).child(remove.w(px(18.)).h(px(18.)).rounded_full().bg(rgb(crate::racks::SURFACE_CARD)).flex().items_center().justify_center().text_color(rgb(crate::racks::TEXT_PRIMARY))))
                .child(recorded(agent, &format!("attachment:{}", item.name), controls)));
            continue;
        }
        let (detail, tint) = match &item.failed {
            Some(why) => (why.clone(), crate::racks::STOPPED),
            None => (item.detail.clone(), crate::racks::TEXT_SECONDARY),
        };
        row = row.child(div().id(gpui::ElementId::Name(format!("attachment-{agent}-{id}").into())).relative().flex_none().w(px(CHIP)).h(px(THUMB)).flex().items_center().gap(px(6.)).px(px(6.)).rounded(px(10.))
            .tooltip(crate::tooltip::tip(&format!("{}\n{detail}", item.name)))
            .bg(rgb(if item.failed.is_some() { crate::racks::DANGER_BG } else { crate::racks::SURFACE_RAISED }))
            .child(thumb)
            .child(div().flex_1().min_w_0().flex().flex_col().overflow_hidden().whitespace_nowrap().text_xs()
                .child(div().text_color(rgb(crate::racks::TEXT_PRIMARY)).text_ellipsis().child(item.name.clone()))
                .child(div().text_color(rgb(tint)).text_ellipsis().child(detail)))
            .child(remove.text_color(rgb(crate::racks::TEXT_SECONDARY)))
            .child(recorded(agent, &format!("attachment:{}", item.name), controls)));
    }
    row
}

/// The command list over the composer: up to `COMMAND_ROWS` rows around the highlight, each the
/// prefixed name and its description, the highlighted one shaded. A click picks a row.
pub(super) fn command_list(agent: &str, harness: &str, rows: &[Command], at: usize, prefix: char, controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> gpui::Div {
    let start = (at + 1).saturating_sub(COMMAND_ROWS);
    let mut list = div().flex_none().flex().flex_col().mt_1().p(px(2.)).rounded_sm().bg(rgb(crate::racks::SURFACE_SHEET)).border_1().border_color(rgb(crate::racks::LINE_HAIRLINE))
        .child(recorded(agent, "command-list", controls));
    for (i, command) in rows.iter().enumerate().skip(start).take(COMMAND_ROWS) {
        let (a, h, name) = (agent.to_owned(), harness.to_owned(), command.name.clone());
        list = list.child(div().relative().h(px(COMMAND_ROW)).flex().items_center().gap_2().px_2().rounded_sm().cursor_pointer().overflow_hidden().whitespace_nowrap()
            .when(i == at, |d| d.bg(rgb(crate::racks::SURFACE_RAISED)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                this.pick_command(&a, &h, &name);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(div().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(format!("{prefix}{}", command.name)))
            .child(div().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(command.description.clone()))
            .child(recorded(agent, &format!("command:{}", command.name), controls)));
    }
    list
}

/// The line under a queued message (Queued, then Send now, Edit, Remove, and Clear queue on the
/// first of two or more), or under the message of a turn that has said nothing yet (Edit). None
/// for any other message. A queued reload has no text to edit, so its line has no Edit.
pub(super) fn queue_line(agent: &str, turn: u64, queued: bool, reload: bool, queue: &QueueView, controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> Option<gpui::Div> {
    let button = |label: &'static str, id: String, act: fn(&mut Client, &str, u64), cx: &mut Context<Client>| {
        let a = agent.to_owned();
        div().relative().cursor_pointer().text_color(rgb(crate::racks::ACCENT))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                act(this, &a, turn);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(label)
            .child(recorded(agent, &id, controls))
    };
    let line = div().flex().gap(px(10.)).pl(px(30.)).text_xs();
    if !queued {
        return (queue.unanswered == Some(turn)).then(|| line.child(button("Edit", format!("unsend:edit:{turn}"), Client::edit_message, cx)));
    }
    let mut line = line.child(div().text_color(rgb(crate::racks::TEXT_SECONDARY)).child("Queued"));
    if queue.sending_now.contains(&turn) {
        return Some(line.child(div().text_color(rgb(crate::racks::ACCENT)).child("Sending now…")));
    }
    line = line.child(button("Send now", format!("queue:now:{turn}"), Client::send_now, cx))
        .when(!reload, |line| line.child(button("Edit", format!("queue:edit:{turn}"), Client::edit_message, cx)))
        .child(button("Remove", format!("queue:remove:{turn}"), Client::remove_queued, cx));
    if queue.queued.len() >= 2 && queue.queued.first() == Some(&turn) {
        line = line.child(button("Clear queue", "queue:clear".into(), |c, a, _| c.clear_queue(a), cx));
    }
    Some(line)
}
