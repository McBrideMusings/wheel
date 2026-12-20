//! What an agent's chat draws, from the lines the shared `wheel-chat` library lays its rows out
//! into (ADR-0067): work lines, runs of calls, reasoning lines and the card of the files a turn
//! edited. The library decides which rows fold into which line and what each line says; this
//! file only draws them, with GPUI. A line opens and closes through the client (`LineCtx::toggle`).
use crate::chat::Texts;
use gpui::{AnyElement, App, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, Styled as _, div, px, rgb, rgba};
use std::{collections::HashSet, rc::Rc};
use wheel_chat::{ChatLayout, ChatRow, ItemKind, LayoutItem, RowKind};
use wheel_gpui_core::{
    markdown::Text,
    racks,
    transcript::{Kind, ToolRow, Transcript, now_secs},
};

/// A tool row's height (D-Main).
pub const TOOL_ROW: f32 = 28.;

/// What a transcript row draws in the list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Draw {
    /// The row on its own line.
    Row,
    /// The line of `items[k]`, a work line or a run of calls, drawn at its first row.
    Item(usize),
    /// The edits card of `items[k]`, drawn under the last row of the turn's last line.
    Edits(usize),
}

/// A transcript's rows as the shared chat library takes them, and what it laid out of them under
/// `layout` while the agent was `busy`; `draws[i]` is what row `i` draws.
#[derive(Default)]
pub struct Lines {
    pub chat: Vec<ChatRow>,
    pub items: Vec<LayoutItem>,
    pub draws: Vec<Vec<Draw>>,
    pub layout: ChatLayout,
    pub busy: bool,
}

/// What a press on a line asks the client: flip one open key, or close a card's diffs.
pub enum Open {
    Flip(String),
    CloseDiffs(i64),
}

/// The client's answer to a press: (agent, what to open or close, the row drawn again).
pub type Toggle = Rc<dyn Fn(&str, Open, usize, &mut App)>;

/// What the client adds to the line of a tool call that edited a file: (its row, the file's
/// path, the line).
pub type EditHook<'a> = Box<dyn Fn(usize, &str, gpui::Div) -> gpui::Div + 'a>;

/// One agent's chat as its lines draw it: its layout, the keys the person opened, the client's
/// toggle, the client's link finder for a text, and what it adds to an edit call's line.
pub struct LineCtx<'a> {
    pub agent: &'a str,
    pub lines: Option<&'a Lines>,
    pub open: Option<&'a HashSet<String>>,
    /// How much of what an open key shows is in view while it opens or closes; None at rest.
    pub grow: Box<dyn Fn(&str) -> Option<f32> + 'a>,
    pub toggle: Toggle,
    pub linked: Box<dyn Fn(&str) -> Text + 'a>,
    pub edit: Option<EditHook<'a>>,
}

pub fn key_work(id: i64) -> String {
    format!("w{id}")
}
pub fn key_tool(id: i64) -> String {
    format!("t{id}")
}
/// The row id in a tool call's key (`key_tool`); None for any other key.
pub fn tool_of(key: &str) -> Option<i64> {
    key.strip_prefix('t')?.parse().ok()
}
pub fn key_fold(id: i64) -> String {
    format!("k{id}")
}
pub fn key_all(card: i64) -> String {
    format!("e{card}")
}
pub fn key_diff(card: i64, path: &str) -> String {
    format!("d{card}:{path}")
}

/// Lay `t`'s rows out again for `column`, after the rows from `changed` on changed (all of them
/// when `replaced`). Returns the first row whose drawing changed, or `usize::MAX`.
pub fn relayout(column: &mut Lines, t: &Transcript, layout: ChatLayout, busy: bool, changed: Option<usize>, replaced: bool) -> usize {
    let keep = if replaced { 0 } else { changed.unwrap_or(column.chat.len()).min(column.chat.len()) };
    column.chat.truncate(keep);
    column.chat.extend(t.rows[keep..].iter().map(wheel_gpui_core::transcript::Row::chat_row));
    column.layout = layout;
    column.busy = busy;
    column.items = wheel_chat::layout::items(&column.chat, &layout, busy);
    let mut draws = vec![Vec::new(); t.rows.len()];
    for (k, item) in column.items.iter().enumerate() {
        match item.kind {
            ItemKind::Row => draws[item.rows[0] as usize].push(Draw::Row),
            ItemKind::Tools | ItemKind::Work => draws[item.rows[0] as usize].push(Draw::Item(k)),
            ItemKind::Edits => {
                // Always after the turn's other lines.
                if let Some(last) = k.checked_sub(1).and_then(|p| column.items[p].rows.last()) {
                    draws[*last as usize].push(Draw::Edits(k));
                }
            }
        }
    }
    let differs = column.draws.iter().zip(&draws).position(|(a, b)| a != b).unwrap_or(column.draws.len().min(draws.len()));
    column.draws = draws;
    // A line that took in a changed row is drawn again from its first row.
    let from = changed.unwrap_or(usize::MAX);
    let first = column.items.iter().filter(|i| i.kind != ItemKind::Edits && i.rows.last().is_some_and(|&r| r as usize >= from)).filter_map(|i| i.rows.first()).map(|&r| r as usize).min();
    differs.min(first.unwrap_or(usize::MAX)).min(from)
}

/// `+24 −4`, in the colours of the changed lines.
pub fn counts_el(added: u32, removed: u32) -> gpui::Div {
    div().flex_none().flex().gap(px(4.)).text_xs()
        .child(div().text_color(rgb(racks::DONE)).child(format!("+{added}")))
        .child(div().text_color(rgb(racks::STOPPED)).child(format!("\u{2212}{removed}")))
}

pub fn chevron(open: bool) -> gpui::Div {
    div().flex_none().text_size(px(12.)).text_color(rgb(racks::TEXT_TERTIARY)).child(if open { "\u{2304}" } else { "\u{203A}" })
}

/// The lines a changed file shows under its row, removed and added, in the tints the diff uses.
pub fn diff_lines(changes: &[wheel_chat::DiffLine]) -> gpui::Div {
    let mut col = div().flex().flex_col().rounded(px(6.)).overflow_hidden().font_family("Menlo").text_size(px(12.));
    for line in changes {
        let (mark, tint) = if line.added { ("+ ", 0x34C75924) } else { ("- ", 0xFF453A24) };
        col = col.child(div().w_full().bg(rgba(tint)).text_color(rgb(racks::TEXT_PRIMARY)).child(format!("{mark}{}", line.text)));
    }
    col
}

/// The elapsed time a finished row or group shows after its words.
pub fn span_words(rows: &[ChatRow]) -> Option<String> {
    if rows.iter().any(|r| r.open) {
        return None;
    }
    let start = rows.iter().filter_map(|r| r.started).reduce(f64::min)?;
    let end = rows.iter().filter_map(|r| r.ended).reduce(f64::max)?;
    Some(wheel_chat::format_elapsed((end - start).max(0.)))
}


impl LineCtx<'_> {
    fn chat_open(&self, key: &str) -> bool {
        self.open.is_some_and(|open| open.contains(key))
    }

    /// Whether what `key` opens is drawn: it is open, or still closing.
    fn shows(&self, key: &str) -> bool {
        self.chat_open(key) || (self.grow)(key).is_some()
    }

    /// What `key` opens, as much of it as shows now.
    fn grown(&self, key: &str, body: gpui::Div) -> AnyElement {
        match (self.grow)(key) {
            Some(share) => crate::reveal::reveal(gpui::ElementId::Name(format!("grow-{}-{key}", self.agent).into()), share, body).into_any_element(),
            None => body.into_any_element(),
        }
    }

    /// A line that opens and closes when pressed.
    fn disclosure(&self, ix: usize, key: String) -> gpui::Stateful<gpui::Div> {
        let (toggle, agent) = (self.toggle.clone(), self.agent.to_owned());
        let id = gpui::ElementId::Name(format!("chat-{agent}-{ix}-{key}").into());
        div().id(id).cursor_pointer().on_mouse_down(MouseButton::Left, move |_, _, cx: &mut App| {
            toggle(&agent, Open::Flip(key.clone()), ix, cx);
            cx.stop_propagation();
        })
    }

    /// One tool call as its line: glyph, words, counts, how long it ran, and a chevron that opens
    /// it onto what the agent sent with it. `indent` draws it inside an opened work line.
    pub fn tool_line(&self, t: &Transcript, ix: usize, texts: &mut Texts) -> gpui::Div {
        let row = &t.rows[ix];
        let Kind::Tool { id, title, kind, status, content, detail } = &row.kind else { return div() };
        let info = ToolRow::new(title, kind, status, content, detail.as_deref());
        let open = self.chat_open(&key_tool(row.id as i64));
        // HANDOFF.md §4.4: grey glyph, grey text and ›, no background, dots or colour coding.
        let mut line = self.disclosure(ix, key_tool(row.id as i64)).h(px(TOOL_ROW)).flex().gap(px(10.)).items_center().text_size(px(14.)).text_color(rgb(racks::TEXT_SECONDARY))
            .child(div().w(px(18.)).flex_none().flex().justify_center().font_family("Menlo").text_size(px(12.)).child(info.glyph))
            // One line, cut with … at the pane's edge, as ToolViews.swift limits it; the figures after it keep their room.
            .child(div().min_w_0().truncate().child(texts.inline("tool", &(self.linked)(&info.label), racks::TEXT_SECONDARY)));
        if let (Some(a), Some(r)) = (info.added, info.removed) {
            line = line.child(counts_el(a as u32, r as u32));
        }
        // A call that failed or is still waiting says so in words; a finished one says nothing.
        if status != "completed" {
            line = line.child(div().flex_none().text_xs().text_color(rgb(racks::TEXT_TERTIARY)).child(status.clone()));
        }
        if let Some(reason) = info.reason {
            line = line.child(div().text_xs().text_color(rgb(racks::TEXT_TERTIARY)).child(reason));
        }
        if let Some(took) = span_words(std::slice::from_ref(&row.chat_row())) {
            line = line.child(div().flex_none().text_xs().text_color(rgb(racks::TEXT_TERTIARY)).child(took));
        }
        // A call that started a background task still running reads `● running m:ss`.
        if let Some(task) = t.footer.as_ref().and_then(|f| wheel_gpui_core::running::marked(&f.tasks, id)) {
            let now = (now_secs() * 1000.) as u64;
            line = line.child(div().text_xs().text_color(rgb(racks::TEXT_TERTIARY)).child(wheel_gpui_core::running::mark_text(task, now)));
        }
        let line = line.child(chevron(open));
        let el = if open { div().flex().flex_col().child(line).child(self.tool_detail(detail.as_deref().unwrap_or(title), row.chat_row())) } else { div().child(line) };
        match (&self.edit, ToolRow::diff_paths(content).first()) {
            (Some(edit), Some(path)) => edit(ix, path.as_str(), el),
            _ => el,
        }
    }

    /// What an opened call carries: the full call, and the agent's text and diffs.
    fn tool_detail(&self, input: &str, row: ChatRow) -> gpui::Div {
        let caption = |text: &str| div().text_xs().text_color(rgb(racks::TEXT_TERTIARY)).child(text.to_owned());
        let mut card = div().ml(px(20.)).mt_1().p(px(10.)).flex().flex_col().gap(px(8.)).rounded(px(8.)).bg(rgb(racks::SURFACE_CARD))
            .child(div().flex().flex_col().gap(px(3.)).child(caption("Input")).child(div().font_family("Menlo").text_size(px(12.)).text_color(rgb(racks::TEXT_PRIMARY)).child(input.to_owned())));
        let RowKind::Tool { content, .. } = &row.kind else { return card };
        if content.is_empty() {
            return card;
        }
        let mut output = div().flex().flex_col().gap(px(8.)).child(caption("Output"));
        for part in content {
            if let wheel_chat::ToolPart::Text { text } = part {
                output = output.child(div().text_size(px(13.)).text_color(rgb(racks::TEXT_SECONDARY)).child(text.clone()));
            }
        }
        for file in wheel_chat::edits::edits_summary(vec![row.clone()], 50, true).files {
            output = output.child(div().flex().flex_col().gap(px(4.)).child(caption(&file.path)).child(diff_lines(&file.changes)));
        }
        card = card.child(output);
        card
    }

    /// The agent's reasoning as a line: `Thinking` while it streams, `Thought for 4s` once it has
    /// ended, opening onto the whole of it; `chat.thinking` live shows the newest of it under the
    /// line while it streams.
    pub fn thought_el(&self, t: &Transcript, ix: usize, texts: &mut Texts) -> gpui::Div {
        let row = &t.rows[ix];
        let Kind::Thought(text) = &row.kind else { return div() };
        let live = self.lines.is_some_and(|c| c.layout.thinking == wheel_chat::Thinking::Live);
        let open = self.chat_open(&key_tool(row.id as i64));
        let streaming = row.open && live;
        let words = wheel_chat::words::thought_words(row.chat_row(), now_secs());
        let line = self.disclosure(ix, key_tool(row.id as i64)).h(px(TOOL_ROW)).flex().gap(px(10.)).items_center().text_size(px(14.)).text_color(rgb(racks::TEXT_SECONDARY))
            .child(div().w(px(18.)).flex_none().flex().justify_center().font_family("Menlo").text_size(px(12.)).child("\u{25CC}"))
            .child(div().min_w_0().truncate().child(words))
            .child(chevron(open || streaming));
        let mut el = div().flex().flex_col().child(line);
        if open || streaming {
            let shown = if open || !row.open { text.clone() } else { tail(text) };
            el = el.child(div().pl(px(28.)).text_color(rgb(racks::TEXT_TERTIARY)).child(texts.inline("thought", &(self.linked)(&shown), racks::TEXT_TERTIARY)));
        }
        el
    }

    /// A work line or a run of calls: its words, the lines its calls changed, a chevron; opened,
    /// its calls, with each stretch of one kind folded into one line.
    pub fn work_el(&self, t: &Transcript, ix: usize, k: usize, texts: &mut Texts) -> gpui::Div {
        let Some(column) = self.lines else { return div() };
        let item = &column.items[k];
        let rows: Vec<ChatRow> = item.rows.iter().map(|&i| column.chat[i as usize].clone()).collect();
        let key = key_work(rows[0].id);
        let open = self.chat_open(&key);
        let running = rows.iter().any(|r| r.open);
        let words = match item.kind {
            ItemKind::Work => wheel_chat::words::work_line_words(rows.clone(), item.turn, column.layout.work_summary),
            _ => wheel_chat::words::run_line_words(rows.clone()),
        };
        let mut head = self.disclosure(ix, key.clone()).h(px(TOOL_ROW)).flex().gap(px(10.)).items_center().text_size(px(14.)).text_color(rgb(racks::TEXT_SECONDARY))
            .child(div().w(px(18.)).flex_none().flex().justify_center().font_family("Menlo").text_size(px(12.)).child(if running { "\u{25CC}" } else { "\u{2692}" }))
            .child(div().min_w_0().truncate().child(words));
        if !running {
            let total = wheel_chat::edits::edit_totals(rows.clone());
            if total.added + total.removed > 0 {
                head = head.child(counts_el(total.added, total.removed));
            }
        }
        if item.kind != ItemKind::Work || running {
            if let Some(took) = span_words(&rows) {
                head = head.child(div().flex_none().text_xs().text_color(rgb(racks::TEXT_TERTIARY)).child(took));
            }
        }
        let head = head.child(chevron(open));
        if !self.shows(&key) {
            return div().child(head);
        }
        let mut body = div().pl(px(20.)).flex().flex_col();
        for entry in wheel_chat::words::work_entries(rows.clone()) {
            if entry.kind.is_none() {
                body = body.child(self.sub_row(t, item.rows[entry.rows[0] as usize] as usize, texts));
                continue;
            }
            let calls: Vec<usize> = entry.rows.iter().map(|&r| item.rows[r as usize] as usize).collect();
            body = body.child(self.fold_el(t, ix, &calls, &entry.words, texts));
        }
        div().flex().flex_col().child(head).child(self.grown(&key, body))
    }

    /// A call or thought inside an opened line.
    fn sub_row(&self, t: &Transcript, i: usize, texts: &mut Texts) -> gpui::Div {
        match &t.rows[i].kind {
            Kind::Thought(_) => self.thought_el(t, i, texts),
            _ => self.tool_line(t, i, texts),
        }
    }

    /// Consecutive calls of one kind as one line (`Read files 3`) that opens onto each call.
    fn fold_el(&self, t: &Transcript, host: usize, calls: &[usize], words: &str, texts: &mut Texts) -> gpui::Div {
        let Some(column) = self.lines else { return div() };
        let rows: Vec<ChatRow> = calls.iter().map(|&i| column.chat[i].clone()).collect();
        let key = key_fold(rows[0].id);
        let open = self.chat_open(&key);
        let total = wheel_chat::edits::edit_totals(rows.clone());
        let mut head = self.disclosure(host, key.clone()).h(px(TOOL_ROW)).flex().gap(px(10.)).items_center().text_size(px(14.)).text_color(rgb(racks::TEXT_SECONDARY))
            .child(div().w(px(18.)).flex_none().flex().justify_center().font_family("Menlo").text_size(px(12.)).child("\u{2692}"))
            .child(div().min_w_0().truncate().child(words.to_owned()));
        if total.added + total.removed > 0 {
            head = head.child(counts_el(total.added, total.removed));
        }
        if let Some(took) = span_words(&rows) {
            head = head.child(div().flex_none().text_xs().text_color(rgb(racks::TEXT_TERTIARY)).child(took));
        }
        let head = head.child(chevron(open));
        if !self.shows(&key) {
            return div().child(head);
        }
        let mut body = div().pl(px(20.)).flex().flex_col();
        for &i in calls {
            body = body.child(self.tool_line(t, i, texts));
        }
        div().flex().flex_col().child(head).child(self.grown(&key, body))
    }

    /// The card that ends a turn which edited files: how many, the lines added and removed, and a
    /// row per file that opens its diff. It lists `chat.edits.shown` files and folds the rest behind
    /// a `… 17 more files` row that lists them all and reads `Show fewer` after.
    pub fn edits_el(&self, ix: usize, k: usize) -> gpui::Div {
        let Some(column) = self.lines else { return div() };
        let item: &LayoutItem = &column.items[k];
        let rows: Vec<ChatRow> = item.rows.iter().map(|&i| column.chat[i as usize].clone()).collect();
        let card_id = rows[0].id;
        let listed_all = self.chat_open(&key_all(card_id));
        let card = wheel_chat::edits::edits_summary(rows, column.layout.edits_shown, listed_all);
        let any_open = card.files.iter().any(|f| self.chat_open(&key_diff(card_id, &f.path)));
        let link = |text: String| div().text_size(px(14.)).text_color(rgb(racks::ACCENT)).child(text);
        let mut header = div().flex().items_center().gap(px(8.)).text_size(px(14.))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_PRIMARY)).child(card.title.clone()))
            .child(counts_el(card.added, card.removed))
            .child(div().flex_1());
        if any_open {
            let id = gpui::ElementId::Name(format!("edits-collapse-{}-{card_id}", self.agent).into());
            let (toggle, agent) = (self.toggle.clone(), self.agent.to_owned());
            header = header.child(div().id(id).cursor_pointer().child(link("Collapse all".into())).on_mouse_down(MouseButton::Left, move |_, _, cx: &mut App| {
                toggle(&agent, Open::CloseDiffs(card_id), ix, cx);
                cx.stop_propagation();
            }));
        }
        let mut el = div().mt(px(8.)).p(px(10.)).flex().flex_col().gap(px(8.)).rounded(px(10.)).bg(rgb(racks::SURFACE_CARD)).child(header);
        for file in card.files.iter().take(card.listed as usize) {
            let key = key_diff(card_id, &file.path);
            let open = self.chat_open(&key);
            let row = self.disclosure(ix, key.clone()).flex().items_center().gap(px(8.))
                .child(div().min_w_0().flex_1().truncate().font_family("Menlo").text_size(px(12.)).text_color(rgb(racks::ACCENT)).child(file.path.clone()))
                .child(counts_el(file.added, file.removed))
                .child(chevron(open));
            el = el.child(row);
            if self.shows(&key) {
                el = el.child(self.grown(&key, div().child(diff_lines(&file.changes))));
            }
        }
        if let Some(rest) = &card.rest {
            el = el.child(self.disclosure(ix, key_all(card_id)).flex().items_center().gap(px(8.))
                .child(div().flex_1().child(link(rest.words.clone()))).child(counts_el(rest.added, rest.removed)));
        } else if card.show_fewer {
            el = el.child(self.disclosure(ix, key_all(card_id)).child(link("Show fewer".into())));
        }
        el
    }
}

/// The last 400 characters of a thought, cut at a word, with `…` before.
fn tail(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= 400 {
        return text.to_owned();
    }
    let cut: String = chars[chars.len() - 400..].iter().collect();
    let kept = cut.split_once(' ').map_or(cut.as_str(), |(_, rest)| rest);
    format!("\u{2026}{kept}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_key_gives_back_its_row() {
        assert_eq!(tool_of(&key_tool(42)), Some(42));
        assert_eq!(tool_of(&key_work(42)), None);
    }

    #[test]
    fn a_thought_streaming_shows_its_newest_400_characters_cut_at_a_word() {
        assert_eq!(tail("short"), "short");
        let long = format!("{} {}", "a".repeat(500), "tail words here");
        let shown = tail(&long);
        assert!(shown.starts_with('\u{2026}') && shown.ends_with("tail words here") && shown.chars().count() <= 402, "{shown}");
    }
}
