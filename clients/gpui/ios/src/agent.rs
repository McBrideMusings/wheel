//! An agent pane's page: its transcript, attached from wheeld as the Mac attaches it and drawn
//! with the Mac's rows (`wheel_views::chat` for messages and reply blocks,
//! `wheel_views::chat_lines` for tool, thought and work lines). As
//! `apple/iOS/Sources/AgentPane.swift` draws its `TranscriptView`.
use crate::app::{Phone, plugin_key};
use gpui::{AppContext as _, Context, Entity, FollowMode, IntoElement as _, ListAlignment, ListState, ParentElement as _, Styled as _, Window, div, list, prelude::FluentBuilder as _, px, rgb};
use gpui_component::input::{InputEvent, InputState};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};
use wheel_gpui_core::{
    composer, conversations,
    perms::{self, Hands},
    markdown::{self, Block, Text},
    racks,
    running,
    transcript::{Kind, Transcript},
};
use wheel_proto::{ClientMsg, PermInfo, ServerMsg};
use wheel_views::{
    chat::{Press, Texts, blocks_el, reply_action, user_bubble},
    chat_lines::{Draw, LineCtx, Lines, Open, relayout},
    status::{drawn_arc, live_status},
};

/// The transcript's sides, as the SwiftUI page draws them.
const CHAT_SIDE: f32 = 14.;
/// The gap between the transcript and the composer.
const COMPOSER_ABOVE: f32 = 8.;
/// How far past the visible rows the list lays out, so a scroll finds them ready.
const OVERDRAW: f32 = 600.;

/// A reply row's markdown: its text, the blocks parsed from it, the links generation and
/// streaming state they were last linked at, and the linked blocks.
pub(crate) struct Parsed {
    text: String,
    blocks: Rc<Vec<Block>>,
    at: Option<(u64, bool)>,
    linked: Rc<Vec<Block>>,
}

/// One attached agent of one server: its transcript and what the list draws of it.
pub struct PhoneChat {
    pub server: usize,
    pub agent: String,
    pub transcript: Transcript,
    lines: Lines,
    pub(crate) list: ListState,
    count: usize,
    /// The lines the person opened (`chat_lines::key_*`).
    open: HashSet<String>,
    /// Each reply row's markdown, parsed once per text and linked once per links generation:
    /// row id to (text, its blocks, what they were linked at, the linked blocks).
    parsed: HashMap<usize, Parsed>,
    /// The last reply of each finished turn, which carries copy and fork under it.
    reply_ends: Vec<usize>,
    /// The composer's draft, made the first time the page draws, and the placeholder it shows.
    draft: Option<Entity<InputState>>,
    placeholder: String,
    /// The server's refusal of the last message, or why it did not go, beside the draft.
    error: Option<String>,
    /// The request whose card has its ••• open.
    more: Option<String>,
}

impl Phone {
    /// Every agent on the shown page and its neighbours, and every agent the open agents sheet lists,
    /// is attached; any other is detached.
    pub(crate) fn sync_agents(&mut self) {
        let mut near: HashSet<String> = HashSet::new();
        // The agents sheet's tiles show each agent's last message, so while it is open every agent it lists is attached.
        let mut wanted: Vec<(usize, String)> = if self.sheet == Some(crate::sheet::Sheet::Agents) { self.sheet_agents() } else { vec![] };
        if let Some((server, _, leaves)) = self.near_leaves() {
            let near_agents: Vec<String> = leaves.iter().filter(|l| l.kind == "agent").filter_map(|l| l.agent.clone()).collect();
            // A pane card shows its agent's latest reply, so the agents the near chats' cards name are attached too.
            let carded: Vec<String> = near_agents.iter().filter_map(|a| self.chats.get(&plugin_key(server, a))).flat_map(|c| self.carded_agents(c)).collect();
            wanted.extend(near_agents.into_iter().chain(carded).map(|a| (server, a)));
        }
        {
            for (server, agent) in wanted {
                let key = plugin_key(server, &agent);
                near.insert(key.clone());
                if self.chats.contains_key(&key) || !self.remotes.get(server).is_some_and(|r| r.up) {
                    continue;
                }
                let list = ListState::new(0, ListAlignment::Bottom, px(OVERDRAW));
                list.set_follow_mode(FollowMode::Tail);
                self.remotes[server].send(&ClientMsg::AgentAttach { req: None, agent: agent.clone() });
                log::info!("wheel-ios: attach agent {agent}");
                self.chats.insert(key, PhoneChat { server, agent, transcript: Transcript::default(), lines: Lines::default(), list, count: 0, open: HashSet::new(), parsed: HashMap::new(), reply_ends: vec![], draft: None, placeholder: String::new(), error: None, more: None });
            }
        }
        let gone: Vec<String> = self.chats.keys().filter(|k| !near.contains(*k)).cloned().collect();
        for key in gone {
            if let Some(chat) = self.chats.remove(&key)
                && let Some(remote) = self.remotes.get(chat.server)
            {
                remote.send(&ClientMsg::AgentDetach { agent: chat.agent });
            }
        }
    }

    /// The agents of the agent panes `chat`'s cards name.
    fn carded_agents(&self, chat: &PhoneChat) -> Vec<String> {
        let Some(remote) = self.remotes.get(chat.server) else { return vec![] };
        chat.transcript
            .rows
            .iter()
            .filter_map(|r| match &r.kind {
                Kind::Card(wheel_proto::CardRef::Pane { pane }) => Some(pane.as_str()),
                _ => None,
            })
            .filter_map(|pane| remote.layout.spaces.iter().flat_map(|s| s.all()).find(|l| l.id == pane && l.kind == "agent").and_then(|l| l.agent.clone()))
            .collect()
    }

    /// A server's agent message goes to the transcript it is about; the list lays out again the
    /// rows from the first that changed. Returns whether a transcript took it.
    pub(crate) fn on_agent_message(&mut self, server: usize, message: &ServerMsg) -> bool {
        let mut took = false;
        for chat in self.chats.values_mut().filter(|c| c.server == server) {
            if !chat.transcript.on_message(message, &chat.agent) {
                continue;
            }
            took = true;
            let t = &mut chat.transcript;
            let (busy, changed, replaced) = (t.busy(), t.take_changed(), t.take_replaced());
            let layout = chat.lines.layout;
            let mut from = changed.unwrap_or(usize::MAX);
            if changed.is_some() || replaced || chat.lines.busy != busy {
                from = from.min(relayout(&mut chat.lines, t, layout, busy, changed, replaced));
            }
            let ends = t.turn_ends();
            if let Some(moved) = ends.iter().chain(&chat.reply_ends).filter(|ix| !(ends.contains(ix) && chat.reply_ends.contains(ix))).min() {
                from = from.min(*moved);
            }
            chat.reply_ends = ends;
            // A running turn draws its status line after the last row.
            let count = t.rows.len() + usize::from(busy);
            if replaced {
                chat.list.reset(count);
            } else if from < chat.count.max(count) || count != chat.count {
                let from = from.min(chat.count).min(count);
                chat.list.splice(from..chat.count, count - from);
            }
            chat.count = count;
        }
        // A card that names another agent's pane wants that agent attached.
        if took && matches!(message, ServerMsg::Agent { event: wheel_proto::StampedEvent { event: wheel_proto::AgentEvent::Card { .. }, .. }, .. } | ServerMsg::AgentAttached { .. }) {
            self.sync_agents();
        }
        took
    }

    /// The page of agent `agent` of `server`, `h` tall: the transcript over the composer.
    pub(crate) fn agent_page(&mut self, server: usize, agent: Option<&str>, h: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let key = agent.map(|a| plugin_key(server, a));
        let Some(key) = key.filter(|k| self.chats.contains_key(k)) else {
            return div().size_full().flex().items_center().justify_center().text_color(rgb(racks::TEXT_SECONDARY)).child("Attaching…");
        };
        // A launch's sheet opens over the first agent page it shows.
        let (chat_server, chat_agent) = (self.chats[&key].server, self.chats[&key].agent.clone());
        let shown = self.shown_pane().is_some_and(|(s, l)| s == chat_server && l.agent.as_deref() == Some(chat_agent.as_str()));
        let last_tool = self.chats[&key].transcript.rows.iter().rev().find(|r| matches!(r.kind, Kind::Tool { .. })).map(|r| r.id);
        let last_artifact = self.chats[&key].transcript.rows.iter().rev().find_map(|r| match &r.kind {
            Kind::Card(wheel_proto::CardRef::Artifact { id, name, scope, space }) => {
                Some(crate::sheet::Sheet::Artifact { server: chat_server, id: id.clone(), name: name.clone(), scope: scope.name().to_owned(), space: space.clone() })
            }
            _ => None,
        });
        let start = match self.start_sheet.as_deref() {
            Some("tasks") if shown => Some(crate::sheet::Sheet::Tasks { key: key.clone(), detail: None }),
            Some("tool") if shown => last_tool.map(|row| crate::sheet::Sheet::Tool { key: key.clone(), row }),
            Some("settings") if shown => Some(crate::sheet::Sheet::Settings { key: key.clone(), open: None }),
            Some("usage") if shown => Some(crate::sheet::Sheet::Usage { key: key.clone() }),
            Some("artifact") if shown => last_artifact,
            _ => None,
        };
        if let Some(sheet) = start {
            self.start_sheet = None;
            self.open_sheet(sheet, cx);
        }
        let asking = self.asking(&key);
        let own = asking.as_ref().is_some_and(|(_, _, perm)| Some(perm.agent.as_str()) == agent);
        let composer = self.composer(&key, own, window, cx);
        // The card takes what it needs over the composer, leaving the transcript two lines.
        let status_room = if asking.is_some() { crate::tasks::STATUS_LINE } else { 0. };
        let room = h - composer.0 - COMPOSER_ABOVE - status_room - 2. * wheel_views::chat::METRICS.size as f32 * wheel_views::chat::METRICS.line_height as f32;
        let card = asking.map(|(position, count, perm)| {
            let more = self.chats[&key].more.as_deref() == Some(perm.id.as_str());
            let tool = self.chats.get(&plugin_key(server, &perm.agent)).and_then(|c| perms::tool_line(&perm, &c.transcript.rows));
            // Its logo is the letter tile; the SwiftUI app is the iPhone's.
            let machine = self.remotes[server].host_name.clone();
            let mcp = perms::mcp_block(&perm, machine.as_deref(), f32::from(window.viewport_size().width) - 2. * CHAT_SIDE);
            let height = perms::fitted(&perm, tool.as_ref(), mcp.as_ref(), room, Hands::Touch, more);
            (height, self.perm_card(server, &key, &perm, tool.as_ref(), mcp.as_ref(), position, count, height, agent, cx))
        });
        let card_h = card.as_ref().map_or(0., |c| c.0);
        let status = self.status_line(card.is_some());
        let status_h = if status.is_some() { crate::tasks::STATUS_LINE } else { 0. };
        let tasks = self.task_rows(&key, cx);
        let tasks_h = tasks.as_ref().map_or(0., |t| t.0);
        let column_h = (h - composer.0 - COMPOSER_ABOVE - card_h - status_h - tasks_h).max(1.);
        let chat = &self.chats[&key];
        let column = div().flex_none().w_full().h(px(column_h));
        let column = if chat.count == 0 {
            column.flex().items_center().justify_center().text_color(rgb(racks::TEXT_TERTIARY)).child("Give this agent a task.")
        } else {
            let (state, key) = (chat.list.clone(), key.clone());
            column.child(list(state, cx.processor(move |this, ix, _, cx| this.agent_row(&key, ix, cx).into_any_element())).size_full())
        };
        div()
            .w_full()
            .h(px(h))
            .px(px(CHAT_SIDE))
            .flex()
            .flex_col()
            .text_size(px(wheel_views::chat::METRICS.size as f32))
            .text_color(rgb(racks::TEXT_PRIMARY))
            .child(column)
            .children(status)
            .children(tasks.map(|t| t.1))
            .children(card.map(|c| c.1))
            .child(composer.1.mt(px(COMPOSER_ABOVE)))
    }

    /// Chat `key`'s composer and its height: the draft, and the round button that sends it or
    /// stops the running turn.
    /// While the agent's own request waits (`asking`), the card above answers it and the round button's slot stays empty.
    fn composer(&mut self, key: &str, asking: bool, window: &mut Window, cx: &mut Context<Self>) -> (f32, gpui::Div) {
        let (title, busy) = {
            let chat = &self.chats[key];
            (wheel_gpui_core::settings::agent_title(&chat.agent), chat.transcript.busy())
        };
        let placeholder = composer::placeholder("", &title, busy, None);
        let input = match self.chats[key].draft.clone() {
            Some(input) => input,
            None => {
                let input = cx.new(|cx| InputState::new(window, cx).multi_line(true).placeholder(placeholder.clone()));
                // Return puts a new line in the draft, as the SwiftUI composer does; the round button sends it.
                cx.subscribe_in(&input, window, |_, _, _: &InputEvent, _, cx| cx.notify()).detach();
                // A launch's typed text goes into the first agent page it opens.
                let (server, agent) = (self.chats[key].server, self.chats[key].agent.clone());
                let shown = self.shown_pane().is_some_and(|(s, l)| s == server && l.agent.as_deref() == Some(agent.as_str()));
                if let Some(text) = self.start_typed.take_if(|_| shown) {
                    input.update(cx, |state, cx| state.focus(window, cx));
                    // A self-test launch (`WHEEL_IOS_SEND`) then sends the draft as the round button does, as it cannot press.
                    let send = std::env::var_os("WHEEL_IOS_SEND").is_some();
                    let k = key.to_owned();
                    cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(crate::FOCUS_SETTLE).await;
                        let typed = crate::type_into_first_responder(&text);
                        log::info!("wheel-ios self-test: typed {text:?} into the composer, sent={typed}");
                        if send {
                            let _ = this.update_in(cx, |this, window, cx| this.send_draft(&k, window, cx));
                        }
                    })
                    .detach();
                }
                let chat = self.chats.get_mut(key).expect("chat drawn");
                chat.draft = Some(input.clone());
                chat.placeholder = placeholder.clone();
                input
            }
        };
        let pill = self.model_pill(key, Hands::Touch.composer_button(), cx);
        let ring = self.context_ring(key, 40., cx);
        let chat = self.chats.get_mut(key).expect("chat drawn");
        if chat.placeholder != placeholder {
            input.update(cx, |state, cx| state.set_placeholder(placeholder.clone(), window, cx));
            chat.placeholder = placeholder;
        }
        let draft = input.read(cx).value().to_string();
        let width = f32::from(window.viewport_size().width) - 2. * CHAT_SIDE;
        let fit = wheel_views::composer::composer_fit(window, &draft, chat.error.as_deref(), width, Hands::Touch);
        let state = composer::right_button(busy, !draft.trim().is_empty(), false);
        let (symbol, color) = wheel_views::composer::round_symbol(state);
        let icon = wheel_plugin_view::symbols::symbol(&self.symbols, crate::symbols::symbol, symbol, 11., color);
        let (weak, k) = (cx.entity().downgrade(), key.to_owned());
        let press: Press = Rc::new(move |window, cx| {
            let _ = weak.update(cx, |this, cx| {
                match state {
                    composer::RightButton::Stop => this.stop_turn(&k),
                    composer::RightButton::Send => this.send_draft(&k, window, cx),
                    _ => {}
                }
                cx.notify();
            });
        });
        let parts = wheel_views::composer::ComposerBox {
            id: key.to_owned(),
            fit,
            hands: Hands::Touch,
            input: Some(input),
            error: chat.error.clone(),
            muted: false,
            plus: None,
            config: pill.into_iter().collect(),
            ring,
            mic: None,
            round: (!asking).then(|| wheel_views::composer::round_button(key, state, icon, Hands::Touch, press).into_any_element()),
            draft_mark: None,
            box_mark: None,
        };
        (fit.height, wheel_views::composer::composer_box(parts))
    }

    /// The request chat `key`'s composer shows the card for (`perms::for_composer`): its agent's
    /// oldest, else the oldest of the agents whose panes its transcript carries cards for; with its
    /// place among them all, and how many of those ask here.
    fn asking(&self, key: &str) -> Option<(usize, usize, PermInfo)> {
        let chat = self.chats.get(key)?;
        let remote = self.remotes.get(chat.server)?;
        let carded: Vec<&str> = chat
            .transcript
            .rows
            .iter()
            .filter_map(|r| match &r.kind {
                Kind::Card(wheel_proto::CardRef::Pane { pane }) => Some(pane.as_str()),
                _ => None,
            })
            .filter_map(|pane| remote.layout.spaces.iter().flat_map(|s| s.all()).find(|l| l.id == pane && l.kind == "agent").and_then(|l| l.agent.as_deref()))
            .collect();
        let (position, perm) = perms::for_composer(&remote.perms, &chat.agent, &carded)?;
        let count = remote.perms.iter().filter(|p| p.agent == chat.agent || carded.contains(&p.agent.as_str())).count();
        Some((position, count, perm.clone()))
    }

    /// The card for `perm` over chat `key`'s composer, `height` tall, for a finger.
    #[allow(clippy::too_many_arguments)] // one call site; each is a distinct input of the card
    fn perm_card(&self, server: usize, key: &str, perm: &PermInfo, tool: Option<&perms::ToolLine>, mcp: Option<&perms::McpBlock>, position: usize, count: usize, height: f32, own: Option<&str>, cx: &mut Context<Self>) -> gpui::Div {
        let weak = cx.entity().downgrade();
        let answer: wheel_views::perms::Answer = Rc::new(move |id: &str, choice: &str, _: &mut Window, cx: &mut gpui::App| {
            let _ = weak.update(cx, |this, cx| {
                log::info!("wheel-ios: answer {id}: {choice}");
                if let Some(remote) = this.remotes.get(server) {
                    remote.send(&ClientMsg::PermAnswer { req: None, id: id.to_owned(), choice: choice.to_owned() });
                }
                cx.notify();
            });
        });
        let (weak, k, id) = (cx.entity().downgrade(), key.to_owned(), perm.id.clone());
        let toggle: Press = Rc::new(move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                if let Some(chat) = this.chats.get_mut(&k) {
                    chat.more = if chat.more.as_ref() == Some(&id) { None } else { Some(id.clone()) };
                }
                cx.notify();
            });
        });
        let foreign = (Some(perm.agent.as_str()) != own).then_some(perm.agent.as_str());
        let more_icon = wheel_plugin_view::symbols::symbol(&self.symbols, crate::symbols::symbol, "ellipsis", 15., racks::TEXT_PRIMARY);
        wheel_views::perms::perm_card(wheel_views::perms::PermCard {
            perm,
            tool,
            mcp,
            logo: None,
            position,
            count,
            keys: false,
            foreign,
            height,
            hands: Hands::Touch,
            more: self.chats.get(key).is_some_and(|c| c.more.as_ref() == Some(&perm.id)),
            toggle_more: Some(toggle),
            more_icon,
            answer,
            mark: &|_| None,
        })
    }

    /// Send chat `key`'s draft and empty it; with the server out of reach the draft stays and the
    /// composer says why.
    fn send_draft(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.chats.get(key) else { return };
        let Some(input) = chat.draft.clone() else { return };
        let text = input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let (server, agent) = (chat.server, chat.agent.clone());
        if !self.remotes.get(server).is_some_and(|r| r.up) {
            self.chats.get_mut(key).expect("chat").error = Some("Not connected to the server; your message is still in the box.".into());
            return;
        }
        let req = self.req();
        self.remotes[server].send(&ClientMsg::AgentSend { req: Some(req), agent: agent.clone(), text: text.clone() });
        log::info!("wheel-ios: send to {agent}, {} chars", text.chars().count());
        let chat = self.chats.get_mut(key).expect("chat");
        chat.error = None;
        chat.list.set_follow_mode(FollowMode::Tail);
        input.update(cx, |state, cx| state.set_value("", window, cx));
    }

    /// Stop chat `key`'s running turn.
    fn stop_turn(&mut self, key: &str) {
        let Some(chat) = self.chats.get(key) else { return };
        log::info!("wheel-ios: stop {}", chat.agent);
        if let Some(remote) = self.remotes.get(chat.server) {
            remote.send(&ClientMsg::AgentCancel { req: None, agent: chat.agent.clone() });
        }
    }

    /// Row `ix` of the chat `key`, as the Mac's `row_of` lays it out: on its own, as the first row
    /// of a work line, and with the edits card under the last line of a turn.
    pub(crate) fn agent_row(&mut self, key: &str, ix: usize, cx: &mut Context<Self>) -> gpui::Div {
        // A reply's markdown is parsed once per text it holds, and linked again when what its
        // links show moved; while the turn runs its last reply may end in half a path.
        if let Some(chat) = self.chats.get_mut(key)
            && let Some(row) = chat.transcript.rows.get(ix)
            && let Kind::Reply(x) = &row.kind
        {
            let streaming = chat.transcript.busy() && ix + 1 == chat.transcript.rows.len();
            let at = (self.links.generation, streaming);
            let id = row.id;
            if chat.parsed.get(&id).is_none_or(|p| p.text != *x) {
                chat.parsed.insert(id, Parsed { text: x.clone(), blocks: Rc::new(markdown::parse(x)), at: None, linked: Rc::default() });
            }
            let parsed = &chat.parsed[&id];
            if parsed.at != Some(at) {
                let blocks = parsed.blocks.clone();
                let linked = Rc::new(self.linked_blocks(key, &blocks, streaming));
                if let Some(p) = self.chats.get_mut(key).and_then(|c| c.parsed.get_mut(&id)) {
                    (p.at, p.linked) = (Some(at), linked);
                }
            }
        }
        let Some(chat) = self.chats.get(key) else { return div() };
        let t = &chat.transcript;
        let Some(row) = t.rows.get(ix) else {
            if !t.busy() {
                return div();
            }
            let (phase, words, since) = running::live_line(t, false);
            return live_status(phase, &words, since, running::turn_started(t), drawn_arc(phase.tint()).into_any_element(), div().into_any_element(), None);
        };
        let plan = chat.lines.draws.get(ix).cloned().unwrap_or_else(|| vec![Draw::Row]);
        if plan.is_empty() {
            return div();
        }
        let weak = cx.entity().downgrade();
        let toggle: wheel_views::chat_lines::Toggle = Rc::new(move |agent, what, ix, cx| {
            let _ = weak.update(cx, |this, cx| {
                // A tool call's line opens its sheet, as the SwiftUI page does; every other line opens in place.
                match &what {
                    Open::Flip(k) if let Some(row) = wheel_views::chat_lines::tool_of(k) => {
                        this.open_sheet(crate::sheet::Sheet::Tool { key: agent.to_owned(), row: row as usize }, cx);
                    }
                    _ => this.toggle_line(agent, what, ix),
                }
                cx.notify();
            });
        });
        let lines = LineCtx { agent: key, lines: Some(&chat.lines), open: Some(&chat.open), toggle, linked: Box::new(|text| self.linked_text(key, text)), edit: None };
        let mut texts = Texts {
            body: wheel_gpui_core::racks::TEXT_REPLY,
            agent: key.to_owned(),
            row: ix,
            next: 0,
            selection: None,
            hover: None,
            drawn: &self.drawn,
            pictures: &self.pictures,
            kept: None,
            overlays: vec![],
            last_layout: None, narrow: true, wraps: &self.wraps,
            images: &self.images,
            dir: String::new(),
            diagrams: &self.diagrams,
            diagram: 0,
            charts: &self.charts,
            chart: 0,
            open_link: Self::link_opener(cx),
            look: Default::default(),
            symbols: &self.symbols,
            raster: crate::symbols::symbol,
        };
        let own = plan.iter().find(|d| !matches!(d, Draw::Edits(_))).copied();
        let el = match own {
            None => div(),
            Some(Draw::Item(k)) => lines.work_el(t, ix, k, &mut texts),
            Some(_) => match &row.kind {
                Kind::User { text, queued } => user_row(text, *queued, &mut texts),
                // Drawn as a queued message is.
                Kind::Reload { text } => user_row(text, true, &mut texts),
                Kind::Reply(_) => {
                    let blocks = chat.parsed.get(&row.id).map(|p| p.linked.clone()).unwrap_or_default();
                    let col = blocks_el(&blocks, &mut texts, &self.highlights, cx);
                    if chat.reply_ends.binary_search(&ix).is_err() {
                        col
                    } else {
                        col.child(self.reply_actions(chat, ix, cx))
                    }
                }
                Kind::Thought(_) => lines.thought_el(t, ix, &mut texts),
                Kind::Tool { .. } => lines.tool_line(t, ix, &mut texts),
                Kind::Plan(entries) => {
                    let mut plan = div().flex().flex_col().text_color(rgb(racks::TEXT_SECONDARY));
                    for e in entries {
                        let mark = match e.status.as_str() {
                            "completed" => "☑",
                            "in_progress" => "◐",
                            _ => "☐",
                        };
                        plan = plan.child(texts.inline("plan", &Text { text: format!("{mark} {}", e.content), runs: vec![] }, racks::TEXT_SECONDARY));
                    }
                    plan
                }
                Kind::Mode(m) => div().text_xs().text_color(rgb(racks::TEXT_SECONDARY)).child(format!("Mode: {m}")),
                Kind::Card(card) => self.card_row(chat.server, ix, card, cx),
                Kind::Notice(x) => div().text_xs().text_color(rgb(racks::TEXT_SECONDARY)).child(texts.inline("notice", &Text { text: x.clone(), runs: vec![] }, racks::TEXT_SECONDARY)),
                Kind::Error(x) => div().text_color(rgb(racks::STOPPED)).child(texts.inline("error", &Text { text: x.clone(), runs: vec![] }, racks::STOPPED)),
            },
        };
        let card = plan.iter().find_map(|d| match d {
            Draw::Edits(k) => Some(*k),
            _ => None,
        });
        let el = match card {
            Some(k) => div().flex().flex_col().child(el).child(lines.edits_el(ix, k)),
            None => el,
        };
        el.w_full().pb_1()
    }

    /// Copy and, when the agent's harness and server can fork, fork, under reply `ix` of `chat`.
    fn reply_actions(&self, chat: &PhoneChat, ix: usize, cx: &mut Context<Self>) -> gpui::Div {
        let (server, agent) = (chat.server, chat.agent.clone());
        let weak = cx.entity().downgrade();
        let copy: Press = Rc::new({
            let (weak, agent) = (weak.clone(), agent.clone());
            move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    let Some(markdown) = this.chats.get(&plugin_key(server, &agent)).and_then(|c| c.transcript.message_markdown(ix)).map(str::to_owned) else { return };
                    log::info!("wheel-ios: copied reply {ix} of {agent}, {} character(s)", markdown.chars().count());
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(markdown));
                });
            }
        });
        let mut actions = div().flex().items_center().gap(px(6.)).child(reply_action(format!("copy-{agent}-{ix}"), "doc.on.doc", "Copy this reply", &self.symbols, crate::symbols::symbol, copy));
        let harness = self.remotes.get(server).and_then(|r| r.layout.spaces.iter().flat_map(|s| s.all()).find(|l| l.agent.as_deref() == Some(agent.as_str())).and_then(|l| l.harness.clone()));
        let can = self.remotes.get(server).and_then(|r| r.offer.as_ref()).is_some_and(|o| o.has("agent_fork")) && conversations::can_fork(harness.as_deref());
        let rewinds = can && self.remotes.get(server).and_then(|r| r.offer.as_ref()).is_some_and(|o| o.has("agent_rewind"));
        if let Some(turns) = chat.transcript.rewind_turns(ix, rewinds) {
            let rewind: Press = Rc::new({
                let (weak, agent) = (weak.clone(), agent.clone());
                move |_, cx| {
                    let agent = agent.clone();
                    let _ = weak.update(cx, |this, _| {
                        log::info!("wheel-ios: rewind {agent} at row {ix}, turn {turns}");
                        let req = this.req();
                        if let Some(remote) = this.remotes.get(server) {
                            remote.send(&ClientMsg::AgentRewind { req: Some(req), agent, turns });
                        }
                    });
                }
            });
            actions = actions.child(reply_action(format!("rewind-{}-{ix}", chat.agent), "arrow.uturn.backward", "Rewind the conversation to the end of this turn; the later turns stay in Conversations", &self.symbols, crate::symbols::symbol, rewind));
        }
        if let Some(turns) = chat.transcript.fork_turns(ix, can) {
            let fork: Press = Rc::new(move |_, cx| {
                let agent = agent.clone();
                let _ = weak.update(cx, |this, _| {
                    log::info!("wheel-ios: fork {agent} at row {ix}, turn {turns}");
                    let req = this.req();
                    if let Some(remote) = this.remotes.get(server) {
                        remote.send(&ClientMsg::AgentFork { req: Some(req), agent, turns });
                    }
                });
            });
            actions = actions.child(reply_action(format!("fork-{}-{ix}", chat.agent), "arrow.triangle.branch", "Fork the conversation through this turn into a new pane", &self.symbols, crate::symbols::symbol, fork));
        }
        actions
    }

    /// Open or close a line of chat `key`; its row `ix` is measured again.
    fn toggle_line(&mut self, key: &str, what: Open, ix: usize) {
        let Some(chat) = self.chats.get_mut(key) else { return };
        match what {
            Open::Flip(k) => {
                if !chat.open.remove(&k) {
                    chat.open.insert(k);
                }
            }
            Open::CloseDiffs(card) => {
                let prefix = format!("d{card}:");
                chat.open.retain(|k| !k.starts_with(&prefix));
            }
        }
        chat.list.remeasure_items(ix..ix + 1);
    }
}

/// A message the person sent, at the transcript's right; a queued one says so above it.
fn user_row(text: &str, queued: bool, texts: &mut Texts) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .items_end()
        .pb_1()
        .when(queued, |d| d.child(div().text_xs().text_color(rgb(racks::TEXT_TERTIARY)).child("queued")))
        .child(user_bubble(div().child(texts.inline("user", &Text { text: text.to_owned(), runs: vec![] }, racks::TEXT_PRIMARY))))
}
