//! An agent pane's page: its transcript, attached from wheeld as the Mac attaches it and drawn
//! with the Mac's rows (`wheel_views::chat` for messages and reply blocks,
//! `wheel_views::chat_lines` for tool, thought and work lines). As
//! `apple/iOS/Sources/AgentPane.swift` draws its `TranscriptView`.
use crate::app::{Phone, plugin_key};
use gpui::{Context, FollowMode, IntoElement as _, ListAlignment, ListState, ParentElement as _, Styled as _, div, list, prelude::FluentBuilder as _, px, rgb};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};
use wheel_gpui_core::{
    markdown::{self, Block, Text},
    racks,
    transcript::{Kind, Transcript},
};
use wheel_proto::{ClientMsg, ServerMsg};
use wheel_views::{
    chat::{Texts, block_el, user_bubble},
    chat_lines::{Draw, LineCtx, Lines, Open, relayout},
};

/// The transcript's sides (Racks `chatSide`).
const CHAT_SIDE: f32 = 20.;
/// How far past the visible rows the list lays out, so a scroll finds them ready.
const OVERDRAW: f32 = 600.;

/// One attached agent of one server: its transcript and what the list draws of it.
pub struct PhoneChat {
    pub server: usize,
    pub agent: String,
    pub transcript: Transcript,
    lines: Lines,
    list: ListState,
    count: usize,
    /// The lines the person opened (`chat_lines::key_*`).
    open: HashSet<String>,
    /// Each reply row's markdown, parsed once per text: row id to (text, blocks).
    parsed: HashMap<usize, (String, Rc<Vec<Block>>)>,
}

impl Phone {
    /// Every agent on the shown page and its neighbours is attached; an agent no longer near the
    /// screen is detached.
    pub(crate) fn sync_agents(&mut self) {
        let mut near: HashSet<String> = HashSet::new();
        if let Some((server, _, leaves)) = self.near_leaves() {
            for agent in leaves.iter().filter(|l| l.kind == "agent").filter_map(|l| l.agent.clone()) {
                let key = plugin_key(server, &agent);
                near.insert(key.clone());
                if self.chats.contains_key(&key) || !self.remotes.get(server).is_some_and(|r| r.up) {
                    continue;
                }
                let list = ListState::new(0, ListAlignment::Bottom, px(OVERDRAW));
                list.set_follow_mode(FollowMode::Tail);
                self.remotes[server].send(&ClientMsg::AgentAttach { req: None, agent: agent.clone() });
                log::info!("wheel-ios: attach agent {agent}");
                self.chats.insert(key, PhoneChat { server, agent, transcript: Transcript::default(), lines: Lines::default(), list, count: 0, open: HashSet::new(), parsed: HashMap::new() });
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
            let count = t.rows.len();
            if replaced {
                chat.list.reset(count);
            } else if from < chat.count.max(count) || count != chat.count {
                let from = from.min(chat.count).min(count);
                chat.list.splice(from..chat.count, count - from);
            }
            chat.count = count;
        }
        took
    }

    /// The page of agent `agent` of `server`.
    pub(crate) fn agent_page(&mut self, server: usize, agent: Option<&str>, h: f32, cx: &mut Context<Self>) -> gpui::Div {
        let key = agent.map(|a| plugin_key(server, a));
        let Some(chat) = key.as_ref().and_then(|k| self.chats.get(k)) else {
            return div().size_full().flex().items_center().justify_center().text_color(rgb(racks::TEXT_SECONDARY)).child("Attaching…");
        };
        if chat.count == 0 {
            return div().size_full().flex().items_center().justify_center().text_color(rgb(racks::TEXT_TERTIARY)).child("Give this agent a task.");
        }
        let (state, key) = (chat.list.clone(), key.unwrap_or_default());
        div().w_full().h(px(h)).px(px(CHAT_SIDE)).text_color(rgb(racks::TEXT_PRIMARY)).child(list(state, cx.processor(move |this, ix, _, cx| this.agent_row(&key, ix, cx).into_any_element())).size_full())
    }

    /// Row `ix` of the chat `key`, as the Mac's `row_of` lays it out: on its own, as the first row
    /// of a work line, and with the edits card under the last line of a turn.
    fn agent_row(&mut self, key: &str, ix: usize, cx: &mut Context<Self>) -> gpui::Div {
        // A reply's markdown is parsed once per text it holds.
        if let Some(chat) = self.chats.get_mut(key)
            && let Some(row) = chat.transcript.rows.get(ix)
            && let Kind::Reply(x) = &row.kind
            && chat.parsed.get(&row.id).is_none_or(|(old, _)| old != x)
        {
            chat.parsed.insert(row.id, (x.clone(), Rc::new(markdown::parse(x))));
        }
        let Some(chat) = self.chats.get(key) else { return div() };
        let t = &chat.transcript;
        let Some(row) = t.rows.get(ix) else { return div() };
        let plan = chat.lines.draws.get(ix).cloned().unwrap_or_else(|| vec![Draw::Row]);
        if plan.is_empty() {
            return div();
        }
        let weak = cx.entity().downgrade();
        let toggle: wheel_views::chat_lines::Toggle = Rc::new(move |agent, what, ix, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.toggle_line(agent, what, ix);
                cx.notify();
            });
        });
        let lines = LineCtx { agent: key, lines: Some(&chat.lines), open: Some(&chat.open), toggle, linked: Box::new(|text| Text { text: text.to_owned(), runs: vec![] }) };
        let mut texts = Texts {
            agent: key.to_owned(),
            row: ix,
            next: 0,
            selection: None,
            hover: None,
            drawn: &self.drawn,
            kept: None,
            images: &self.images,
            dir: String::new(),
            diagrams: &self.diagrams,
            diagram: 0,
            charts: &self.charts,
            chart: 0,
            open_link: Rc::new(|_, address, _, _, _| log::info!("wheel-ios: link {address} (links open in a later slice)")),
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
                    let blocks = chat.parsed.get(&row.id).map(|(_, b)| b.clone()).unwrap_or_default();
                    let mut col = div().flex().flex_col().gap_1().text_color(rgb(racks::TEXT_PRIMARY));
                    for block in blocks.iter() {
                        col = col.child(block_el(block, &mut texts, &self.highlights, cx));
                    }
                    col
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
                // A card row draws a pane or an artifact; cards come with the pane list (slice 7).
                Kind::Card(_) => div(),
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
