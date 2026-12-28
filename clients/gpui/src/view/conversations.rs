//! The Conversations popover (ConversationPicker.swift) as the client draws it: the pane menu's
//! Conversations… on an agent pane opens it under that pane's header, with a search field, New
//! conversation, then the agent's conversations under their day headings, the current one ticked.
//! A row resumes its conversation, New conversation starts one, and the popover closes when
//! wheeld says the agent is in it. The model is `crate::conversations`.
use super::*;
use super::settings::{BOX, DIM, LINE, PANEL, TEXT, now_ms};
use crate::tooltip::tip;
use wheel_views::chat::{Press, reply_action};
use crate::conversations::{self as conv, Listing, Popover, PAGE, RECENT, RECENT_CARDS};
use wheel_proto::ConversationInfo;
use serde_json::Value;

/// The popover's width, and the list's height (`ConversationPicker`'s 340 and 360).
const WIDTH: f32 = 340.;
const LIST_H: f32 = 360.;
/// The Recent shortcut's widest (`RecentConversations`' `maxWidth: 360`).
const RECENT_W: f32 = 360.;
/// What an empty transcript says above the shortcut (`AgentTranscript`'s `empty`).
pub(super) const EMPTY_PROMPT: &str = "Give this agent a task.";

impl Client {
    pub(super) fn agent_in(&self, pane: &str) -> Option<String> {
        self.spaces.iter().flat_map(|s| std::iter::once(&s.root).chain(&s.popped).chain(&s.backgrounded)).flat_map(leaves_of)
            .find(|l| l.id == pane && l.kind == "agent").and_then(|l| l.agent.clone())
    }
    /// Open the popover over `pane`'s agent and ask for the newest page.
    pub fn open_conversations(&mut self, pane: &str) -> bool {
        let Some(agent) = self.agent_in(pane) else { return false };
        self.close_pane_menu();
        self.log(format!("conversations opened for {agent} in pane {pane}"));
        self.conversations.open = Some(Popover { pane: pane.to_owned(), agent: agent.clone(), query: String::new(), listing: Listing::Loading, more: false, loading_more: false, asked_at: None });
        self.conversations.errors.remove(&agent);
        self.list_conversations();
        self.sync_overlay();
        true
    }
    pub fn close_conversations(&mut self) {
        if self.conversations.open.take().is_some() {
            self.sync_overlay();
        }
    }
    /// The newest page, replacing what the popover holds.
    fn list_conversations(&mut self) {
        let Some(agent) = self.conversations.open.as_ref().map(|p| p.agent.clone()) else { return };
        if self.link != Link::Up {
            if let Some(p) = self.conversations.open.as_mut() {
                p.listing = Listing::Failed("Not connected to wheeld.".into());
                p.more = false;
            }
            return;
        }
        let req = self.req();
        self.conversations.begin_listing(req, &agent);
        self.log(format!("conversations ask {agent}, {PAGE} at most"));
        self.send(&ClientMsg::AgentConversationLs { req: Some(req), agent, limit: Some(PAGE), before: None, before_id: None });
    }
    /// The page after the last row held, when older ones remain and none is on its way.
    pub(super) fn more_conversations(&mut self) {
        if self.link != Link::Up {
            return;
        }
        let Some((agent, before, before_id)) = self.conversations.next_page() else { return };
        let req = self.req();
        self.conversations.begin_more(req, &agent);
        self.log(format!("conversations ask {agent} for {PAGE} after {before} {before_id}"));
        self.send(&ClientMsg::AgentConversationLs { req: Some(req), agent, limit: Some(PAGE), before: Some(before), before_id: Some(before_id) });
    }
    /// Put `agent` in a new conversation (`id` None) or the past one `id`. A past one another
    /// pane is in now is never resumed here: that pane is shown instead.
    pub fn switch_conversation(&mut self, agent: &str, id: Option<&str>) {
        let pane = self.agent_pane_id(agent);
        if let Some(elsewhere) = id.zip(pane).and_then(|(id, pane)| self.open_elsewhere(&pane, id)) {
            self.go_to_open_conversation(&elsewhere.pane);
            return;
        }
        if self.link != Link::Up || self.conversation_block(agent).is_some() {
            return;
        }
        let req = self.req();
        if !self.conversations.begin_switch(req, agent, id) {
            return;
        }
        self.log(format!("conversation switch {agent} to {}", id.unwrap_or("a new one")));
        let agent = agent.to_owned();
        self.send(&match id {
            Some(id) => ClientMsg::AgentConversationResume { req: Some(req), agent, id: id.to_owned() },
            None => ClientMsg::AgentConversationNew { req: Some(req), agent },
        });
    }
    /// The agent pane (not a mirror) that holds `agent`.
    pub(super) fn agent_pane_id(&self, agent: &str) -> Option<String> {
        self.spaces.iter().flat_map(|s| s.all()).find(|l| l.kind == "agent" && l.mirror.is_none() && l.agent.as_deref() == Some(agent)).map(|l| l.id.clone())
    }
    /// The pane other than `pane` that is in conversation `id` now, and what a row calls it.
    pub(super) fn open_elsewhere(&self, pane: &str, id: &str) -> Option<Elsewhere> {
        let leaf = conv::open_in(self.spaces.iter().flat_map(|s| s.all()), pane, id)?;
        let space = self.space_holding(&leaf.id).map(|s| s.name.clone()).unwrap_or_default();
        // The tag names the pane by id, as its header does: an agent pane's name is usually the
        // conversation's own title, which the row already shows.
        let tip = format!("Open in {space} · {} ({}). Go to that pane", self.pane_label(leaf), leaf.id);
        Some(Elsewhere { pane: leaf.id.clone(), name: leaf.id.clone(), tip })
    }
    /// Show `pane`, which holds the conversation a resume row named: its space, then the pane with
    /// the keyboard, or, for a backgrounded one, the tray that lists it.
    pub fn go_to_open_conversation(&mut self, pane: &str) {
        self.close_conversations();
        self.log(format!("conversation is open in pane {pane}: showing it"));
        self.reveal_pane(pane);
    }
    /// Show `pane`: its space, then the pane with the keyboard, or, for a backgrounded one, the
    /// tray that lists it. False when no space holds it.
    pub fn reveal_pane(&mut self, pane: &str) -> bool {
        let Some(space) = self.space_holding(pane).map(|s| s.id.clone()) else { return false };
        self.show_space_anywhere(&space);
        if self.site_of(pane) == Some(wheel_proto::PaneSite::Backgrounded) {
            if !self.tray_is_open() {
                self.toggle_tray();
            }
        } else {
            self.jump_to(pane);
        }
        true
    }
    /// Whether `agent`'s harness and wheeld can fork its conversation at a turn (`AppModel`'s
    /// `canFork`: `AgentPanes.canFork` and wheeld listing `agent_fork`).
    pub fn can_fork(&self, agent: &str) -> bool {
        self.server_has("agent_fork")
            && self.spaces.iter().flat_map(|s| s.all()).find(|l| l.agent.as_deref() == Some(agent)).is_some_and(|l| conv::can_fork(l.harness.as_deref()))
    }
    /// Fork `agent`'s conversation through the turn of reply `ix` (`ChatFork.swift`'s `fork`):
    /// wheeld splits a new agent pane right of this one holding it through that reply.
    pub fn fork(&mut self, agent: &str, ix: usize) {
        let can = self.can_fork(agent);
        let Some(turns) = self.transcripts.get(agent).and_then(|t| t.fork_turns(ix, can)) else { return };
        self.press(format!("fork {agent} {ix}"));
        self.log(format!("transcript {agent}: fork at row {ix}, turn {turns}"));
        let req = self.agent_req(agent, false, None);
        self.send(&ClientMsg::AgentFork { req: Some(req), agent: agent.to_owned(), turns });
    }
    /// Rewind `agent` to the end of the turn of row `ix`: wheeld moves it into a copy of its
    /// conversation cut there, and the conversation it leaves stays in Conversations.
    pub fn rewind(&mut self, agent: &str, ix: usize) {
        let can = self.can_fork(agent) && self.server_has("agent_rewind");
        let Some(turns) = self.transcripts.get(agent).and_then(|t| t.rewind_turns(ix, can)) else { return };
        if self.link != Link::Up || self.conversation_block(agent).is_some() {
            return;
        }
        let req = self.req();
        if !self.conversations.begin_switch(req, agent, Some("rewind")) {
            return;
        }
        self.press(format!("rewind {agent} {ix}"));
        self.log(format!("transcript {agent}: rewind at row {ix}, turn {turns}"));
        self.send(&ClientMsg::AgentRewind { req: Some(req), agent: agent.to_owned(), turns });
    }
    /// Put reply `ix`'s Markdown on the clipboard, as RowView.swift's copy button does.
    pub fn copy_reply(&mut self, agent: &str, ix: usize, cx: &mut Context<Self>) {
        let Some(markdown) = self.transcripts.get(agent).and_then(|t| t.message_markdown(ix)).map(str::to_owned) else { return };
        self.press(format!("copy {agent} {ix}"));
        self.log(format!("transcript {agent}: copied reply {ix}, {} character(s)", markdown.chars().count()));
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(markdown));
    }
    /// The copy button on reply `ix`, with RowView.swift's glyph and tooltip.
    pub(super) fn copy_button(&self, agent: &str, ix: usize, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (a, weak) = (agent.to_owned(), cx.entity().downgrade());
        let press: Press = Rc::new(move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.copy_reply(&a, ix, cx);
                cx.notify();
            });
        });
        reply_action(format!("copy-{agent}-{ix}"), "doc.on.doc", "Copy this reply", &self.symbols, crate::appkit::images::symbol, press).child(recorded(agent, &format!("copy:{ix}"), &self.controls))
    }
    /// The branch button under or over reply `ix`, with RowView.swift's tooltip.
    pub(super) fn fork_button(&self, agent: &str, ix: usize, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (a, weak) = (agent.to_owned(), cx.entity().downgrade());
        let press: Press = Rc::new(move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.fork(&a, ix);
                cx.notify();
            });
        });
        reply_action(format!("fork-{agent}-{ix}"), "arrow.triangle.branch", "Fork the conversation through this turn into a new pane", &self.symbols, crate::appkit::images::symbol, press).child(recorded(agent, &format!("fork:{ix}"), &self.controls))
    }
    /// The rewind button under reply `ix`.
    pub(super) fn rewind_button(&self, agent: &str, ix: usize, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (a, weak) = (agent.to_owned(), cx.entity().downgrade());
        let press: Press = Rc::new(move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.rewind(&a, ix);
                cx.notify();
            });
        });
        reply_action(format!("rewind-{agent}-{ix}"), "arrow.uturn.backward", "Rewind the conversation to the end of this turn; the later turns stay in Conversations", &self.symbols, crate::appkit::images::symbol, press).child(recorded(agent, &format!("rewind:{ix}"), &self.controls))
    }
    /// Why the rows cannot be picked now, or None.
    pub(super) fn conversation_block(&self, agent: &str) -> Option<&'static str> {
        let t = self.transcripts.get(agent);
        conv::block(self.conversations.switching.contains_key(agent), t.is_some_and(Transcript::busy), t.is_some_and(|t| !t.queued_turns().is_empty()))
    }
    /// An empty transcript as `TranscriptView` draws it: the prompt, and under it the Recent
    /// shortcut, centred in the column. The shortcut asks wheeld for the newest conversations the
    /// first time it is drawn for an agent; its three card places are always laid out, so the
    /// prompt never moves when the list arrives.
    pub(super) fn empty_conversation(&mut self, pane: &str, agent: &str, cx: &mut Context<Self>) -> gpui::Div {
        self.note_blank(pane, agent);
        if !self.conversations.recent.contains_key(agent) && self.link == Link::Up {
            let req = self.req();
            self.conversations.begin_recent(req, agent);
            self.log(format!("recent conversations ask {agent}, {RECENT} at most"));
            self.send(&ClientMsg::AgentConversationLs { req: Some(req), agent: agent.to_owned(), limit: Some(RECENT), before: None, before_id: None });
        }
        let cards = self.conversations.recent_cards(agent);
        let shown = !cards.is_empty();
        let block = self.conversation_block(agent);
        let switching = self.conversations.switching.get(agent).cloned();
        let rec = |id: &str| recorded(agent, id, &self.controls).into_any_element();
        let now = (now_ms() / 1000) as i64;
        let mut show_all = div().id(gpui::ElementId::Name(format!("recent-show-all-{agent}").into())).relative().text_xs().text_color(rgb(crate::racks::ACCENT));
        if shown {
            let pane = pane.to_owned();
            show_all = show_all.cursor_pointer().hover(|s| s.underline()).child(rec("recent:show-all"))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.open_conversations(&pane);
                    cx.notify();
                }));
        }
        let mut recent = div().w_full().max_w(px(RECENT_W)).flex().flex_col().gap(px(6.))
            .child(div().flex().items_center().px(px(8.)).text_xs()
                .child(div().flex_1().text_color(rgb(crate::racks::TEXT_TERTIARY)).child("Recent"))
                .child(show_all.child("Show all…")));
        for slot in 0..RECENT_CARDS {
            recent = recent.child(match cards.get(slot) {
                Some(c) => {
                    let name = conv::name(c);
                    let busy = switching.as_deref() == Some(c.id.as_str());
                    let elsewhere = self.open_elsewhere(pane, &c.id);
                    let enabled = block.is_none() || elsewhere.is_some();
                    let (base, time, mark, tooltip) = match &elsewhere {
                        Some(e) => (open_base(), Some(format!("Open in {}", e.name)), Some("↗"), e.tip.clone()),
                        None => (row_base(true, enabled, enabled), conv::age(conv::updated(c), now), busy.then_some("…"), block.unwrap_or(&name).to_owned()),
                    };
                    let mut row = card(base, c, &name, time, mark)
                        .id(gpui::ElementId::Name(format!("recent-{agent}-{}", c.id).into()))
                        .child(rec(&format!("recent:{}", c.id)))
                        .tooltip(tip(&tooltip));
                    if shown && enabled {
                        row = row.on_mouse_down(MouseButton::Left, pick(cx, agent.to_owned(), Some(c.id.clone())));
                    }
                    row.into_any_element()
                }
                None => blank_card(row_base(true, false, true)).into_any_element(),
            });
        }
        // Hidden, and deaf to the pointer, until a conversation other than this one is listed.
        if !shown {
            recent = recent.opacity(0.);
        }
        div().size_full().flex().flex_col().items_center().justify_center().gap(px(12.)).p(px(24.))
            .child(div().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(EMPTY_PROMPT))
            .child(recent)
    }
    /// The Recent shortcut for `/state` and the check: what it holds and the cards it draws.
    pub fn recent_json(&self, agent: &str) -> Value {
        let now = (now_ms() / 1000) as i64;
        let listing = match self.conversations.recent.get(agent) {
            None => "none".to_owned(),
            Some(Listing::Loading) => "loading".to_owned(),
            Some(Listing::Failed(m)) => format!("failed: {m}"),
            Some(Listing::Loaded(_)) => "loaded".to_owned(),
        };
        let pane = self.agent_pane_id(agent).unwrap_or_default();
        let cards: Vec<Value> = self.conversations.recent_cards(agent).into_iter()
            .map(|c| serde_json::json!({"id": c.id, "title": conv::name(c), "age": conv::age(conv::updated(c), now), "open_in": self.open_elsewhere(&pane, &c.id).map(|e| e.pane)})).collect();
        serde_json::json!({"listing": listing, "cards": cards, "block": self.conversation_block(agent)})
    }
    /// A `conversations`, a `conversation` or a refusal of one of this popover's requests.
    pub(super) fn on_conversations_message(&mut self, message: &ServerMsg) -> bool {
        match message {
            ServerMsg::Conversations { req, agent, conversations, more } => {
                // The Recent shortcut's answer is no popover page: it asks for no next page.
                if self.conversations.is_recent(*req) {
                    self.log(format!("agent {agent} listed {} recent conversations", conversations.len()));
                    return self.conversations.listed(*req, conversations, *more);
                }
                let ours = self.conversations.listed(*req, conversations, *more);
                if ours {
                    self.log(format!("agent {agent} listed {} conversations, more: {more}", conversations.len()));
                    // A search looks through every conversation, so each page asks for the next.
                    if self.conversations.open.as_ref().is_some_and(|p| !p.query.is_empty()) {
                        self.more_conversations();
                    }
                }
                ours
            }
            ServerMsg::Conversation { req, agent, id } => {
                let ours = self.conversations.switched(*req);
                if ours {
                    self.log(format!("agent {agent} is in conversation {id}"));
                    self.sync_overlay();
                }
                ours
            }
            ServerMsg::Error { req: Some(req), message, .. } => self.conversations.refused(*req, message),
            _ => false,
        }
    }
    /// A key the popover's search leaves while the popover is open: Esc closes it.
    pub fn conversations_key(&mut self, key: &str) {
        if key == "escape" {
            self.close_conversations();
        }
    }
    /// The popover for `/state`.
    pub fn conversations_json(&self) -> Value {
        let Some(p) = &self.conversations.open else { return Value::Null };
        let now = (now_ms() / 1000) as i64;
        let (listing, rows) = match &p.listing {
            Listing::Loading => ("loading".to_owned(), vec![]),
            Listing::Failed(m) => (format!("failed: {m}"), vec![]),
            Listing::Loaded(all) => ("loaded".to_owned(), conv::grouped(&conv::matches(all, &p.query), now).into_iter().flat_map(|(day, rows)| rows.into_iter().map(move |c| serde_json::json!({
                "id": c.id, "title": conv::name(c), "day": day.label(), "time": conv::time(conv::updated(c), day), "current": c.current, "reply": c.last_reply, "open_in": self.open_elsewhere(&p.pane, &c.id).map(|e| e.pane),
            }))).collect()),
        };
        serde_json::json!({
            "pane": p.pane, "agent": p.agent, "query": p.query, "listing": listing, "rows": rows, "more": p.more, "loading_more": p.loading_more,
            "switching": self.conversations.switching.get(&p.agent), "block": self.conversation_block(&p.agent),
            "note": self.conversations.note(&p.agent),
        })
    }

    pub(super) fn conversations_overlay(&mut self, width: f32, height: f32, cx: &mut Context<Self>) -> gpui::Div {
        let p = self.conversations.open.clone().expect("drawn only while open");
        let agent = p.agent.clone();
        let block = self.conversation_block(&agent);
        let switching = self.conversations.switching.get(&agent).cloned();
        let controls = self.controls.clone();
        let rec = |id: &str| recorded(&agent, id, &controls).into_any_element();
        let field = self.field_element(&super::fields::FieldId::ConversationSearch, &p.query);
        // New conversation: one plain line, disabled (dimmed) while a turn runs or a switch waits.
        let mut new_row = row_base(false, block.is_none(), block.is_none()).id("conversation-new").child(rec("conversation:new"))
            .child(div().w(px(14.)).flex_none().child(if switching.as_deref() == Some("") { "…" } else { "+" }))
            .child(div().child("New conversation"));
        new_row = new_row.tooltip(tip(block.unwrap_or("Start a new conversation")));
        if block.is_none() {
            new_row = new_row.on_mouse_down(MouseButton::Left, pick(cx, agent.clone(), None));
        }
        // The next page is asked for when a scroll brings the list's end into view (the Swift
        // row's onAppear), never from the frame itself, whose scroll extent is the last layout's.
        let mut list = div().id("conversations-list").flex().flex_col().gap(px(6.)).w_full().h(px(LIST_H)).overflow_y_scroll().track_scroll(&self.conversations_scroll).child(rec("conversations-list"))
            .on_scroll_wheel(cx.listener(|this, _, _, cx| {
                let s = &this.conversations_scroll;
                if f32::from(s.max_offset().y) + f32::from(s.offset().y) < 40. {
                    this.more_conversations();
                    cx.notify();
                }
            }));
        match &p.listing {
            Listing::Loading => list = list.child(centred("Loading…")),
            Listing::Failed(m) => list = list.child(centred(m)),
            Listing::Loaded(all) => {
                let shown = conv::matches(all, &p.query);
                if shown.is_empty() && !p.more {
                    list = list.child(centred(if all.is_empty() { "No conversations in this directory yet." } else { "Nothing matches." }));
                }
                let now = (now_ms() / 1000) as i64;
                for (day, rows) in conv::grouped(&shown, now) {
                    list = list.child(div().px(px(8.)).pt(px(4.)).text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(day.label()));
                    for c in rows {
                        let elsewhere = if c.current { None } else { self.open_elsewhere(&p.pane, &c.id) };
                        let enabled = (block.is_none() && !c.current) || elsewhere.is_some();
                        let busy = switching.as_deref() == Some(c.id.as_str());
                        let name = conv::name(c);
                        let (base, time, mark, tooltip) = match &elsewhere {
                            Some(e) => (open_base(), Some(format!("Open in {}", e.name)), "↗", e.tip.clone()),
                            None => (row_base(true, enabled, enabled || c.current), conv::time(conv::updated(c), day), if busy { "…" } else if c.current { "✓" } else { "" }, block.unwrap_or(&name).to_owned()),
                        };
                        let mut row = card(base, c, &name, time, Some(mark))
                            .id(gpui::ElementId::Name(format!("conversation-{}", c.id).into()))
                            .child(rec(&format!("conversation:{}", c.id)))
                            .tooltip(tip(&tooltip));
                        if enabled {
                            row = row.on_mouse_down(MouseButton::Left, pick(cx, agent.clone(), Some(c.id.clone())));
                        }
                        list = list.child(row);
                    }
                }
                if p.loading_more {
                    list = list.child(div().w_full().flex().justify_center().text_xs().text_color(rgb(DIM)).child("Loading…"));
                }
            }
        }
        let refused = self.conversations.errors.contains_key(&agent);
        let card = div().w(px(WIDTH)).flex().flex_col().gap(px(6.)).p(px(10.)).rounded_md().bg(rgb(PANEL)).border_1().border_color(rgb(LINE)).text_color(rgb(TEXT)).text_sm()
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(super::holes::hole(6.))
            .child(div().relative().w_full().px_2().py_1().rounded_sm().bg(rgb(BOX)).border_1().border_color(rgb(LINE)).child(field).child(rec("conversations-search")))
            .child(new_row)
            .child(div().h(px(1.)).w_full().bg(rgb(LINE)))
            .child(list)
            // One slot for both, so nothing moves when a refusal replaces the note.
            .child(div().h(px(30.)).overflow_hidden().text_xs().text_color(rgb(if refused { crate::racks::TEXT_CODE } else { crate::racks::TEXT_TERTIARY })).child(self.conversations.note(&agent)));
        // Under the pane's header, at its right edge, as the Swift popover hangs from the header.
        let (leaves, _) = self.scene();
        let grid_top = self.grid_area().y;
        let r = leaves.iter().find(|l| l.leaf.id == p.pane).map(|l| l.rect).unwrap_or(Rect { x: width - WIDTH - 8., y: grid_top, w: WIDTH, h: 0. });
        let left = (r.x + r.w - WIDTH - 8.).clamp(4., (width - WIDTH - 4.).max(4.));
        let top = (r.y + TITLE + 4.).min((height - LIST_H - 140.).max(grid_top));
        div().absolute().left_0().top_0().w(px(width)).h(px(height))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.close_conversations();
                cx.notify();
            }))
            .child(div().absolute().left(px(left)).top(px(top)).child(card))
    }
}

/// A press that switches `agent` to a new conversation (`id` None) or the past one `id`.
fn pick(cx: &mut Context<Client>, agent: String, id: Option<String>) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
        cx.stop_propagation();
        this.switch_conversation(&agent, id.as_deref());
        cx.notify();
    })
}

/// A list line: a card has a soft fill that deepens under the pointer; a plain line fills only
/// then. Only a pressable line reacts to the pointer; a dimmed one is drawn at 40%.
fn row_base(card: bool, enabled: bool, bright: bool) -> gpui::Div {
    let mut d = div().relative().w_full().flex().items_center().gap(px(6.)).px(px(8.)).py(px(if card { 7. } else { 4. })).rounded(px(6.));
    if card {
        d = d.bg(rgba(crate::racks::REST_RGBA));
    }
    if enabled {
        d = d.cursor_pointer().hover(|s| s.bg(rgba(crate::racks::HOVER_RGBA)));
    }
    if !bright {
        d = d.opacity(0.4);
    }
    d
}

/// A conversation another pane is in now: the pane's id, what the row calls it, and its tooltip.
pub(super) struct Elsewhere {
    pub pane: String,
    pub name: String,
    pub tip: String,
}

/// A card for a conversation another pane is in: an accent tint and outline, always pressable,
/// since pressing it shows that pane rather than resuming here.
fn open_base() -> gpui::Div {
    row_base(false, false, true).cursor_pointer().py(px(7.)).bg(rgba((crate::racks::ACCENT << 8) | 0x1A)).border_1().border_color(rgba((crate::racks::ACCENT << 8) | 0x66))
        .hover(|s| s.bg(rgba((crate::racks::ACCENT << 8) | 0x2E)))
}

/// A conversation's card (`ConversationRow` with `card: true`): its name in semibold with the
/// time at the right, and under them its last reply, which always takes two lines, so every card
/// is the same height. `mark` is the 14 pt slot before the name: the popover always keeps it for
/// its tick, the Recent shortcut only while a switch to the card waits.
fn card(base: gpui::Div, c: &ConversationInfo, name: &str, time: Option<String>, mark: Option<&str>) -> gpui::Div {
    let reply = c.last_reply.as_deref().map(conv::reply).unwrap_or_default();
    let head = div().flex().items_center().gap(px(6.)).w_full().whitespace_nowrap().overflow_hidden()
        .children(mark.map(|m| div().w(px(14.)).flex_none().text_color(rgb(crate::racks::ACCENT)).child(m.to_owned())))
        .child(div().flex_1().overflow_hidden().text_ellipsis().font_weight(FontWeight::SEMIBOLD).child(name.to_owned()))
        .children(time.map(|t| div().flex_none().text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(t)));
    let body = div().h(px(32.)).overflow_hidden().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(styled_reply(reply));
    base.flex_col().items_start().child(head).child(body)
}

/// A card place the Recent shortcut keeps while fewer than three conversations are listed.
fn blank_card(base: gpui::Div) -> gpui::Div {
    base.flex_col().items_start().child(div().w_full().child(" ")).child(div().h(px(32.)))
}

fn centred(text: &str) -> gpui::Div {
    div().w_full().h(px(LIST_H - 20.)).flex().items_center().justify_center().text_xs().text_color(rgb(DIM)).child(text.to_owned())
}

/// A reply's inline Markdown: bold, italic and code drawn, links underlined.
fn styled_reply(t: Text) -> StyledText {
    let highlights: Vec<(Range<usize>, HighlightStyle)> = t.runs.iter().map(|r| (r.range.clone(), HighlightStyle {
        font_weight: r.mark.bold.then_some(FontWeight::BOLD),
        font_style: r.mark.italic.then_some(FontStyle::Italic),
        underline: r.mark.link.as_ref().map(|_| UnderlineStyle { thickness: px(1.), ..Default::default() }),
        color: r.mark.code.then(|| rgb(crate::racks::TEXT_PRIMARY).into()),
        ..Default::default()
    })).collect();
    StyledText::new(t.text).with_highlights(highlights)
}


impl Client {
    /// Say in the app log, once per change, that an agent pane drew its empty prompt and what the
    /// client held for it: the state wheeld last sent, how many times an attach replaced the
    /// rows, the context readout. A blank pane that holds a busy agent or a used context is a
    /// warning, since the transcript it should show did not arrive or was dropped.
    fn note_blank(&mut self, pane: &str, agent: &str) {
        let Some(t) = self.transcripts.get(agent) else { return };
        let context = t.context.map_or("none".to_owned(), |c| format!("{}%", c.percent()));
        let facts = format!("state={} attaches={} context={context} earlier={} link={:?} server={}", t.state, t.attaches, self.earlier_len(agent), self.link, self.endpoint.server());
        if self.blank_logged.get(agent) == Some(&facts) {
            return;
        }
        let suspicious = t.busy() || t.context.is_some_and(|c| c.used > 0);
        let level = if suspicious { wheel_gpui_core::applog::Level::Warning } else { wheel_gpui_core::applog::Level::Info };
        wheel_gpui_core::applog::log(level, wheel_gpui_core::applog::area::CHAT, &format!("transcript {agent} in pane {pane}: empty prompt drawn, {facts}{}", if suspicious { " (the agent is busy or has context, yet no rows)" } else { "" }));
        self.blank_logged.insert(agent.to_owned(), facts);
    }
}
