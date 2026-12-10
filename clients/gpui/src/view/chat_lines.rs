//! What an agent's chat draws, from the lines the shared `wheel-chat` library lays its rows out
//! into (ADR-0067): work lines, runs of calls, reasoning lines and the card of the files a turn
//! edited. The library decides which rows fold into which line and what each line says; this
//! file only draws them, with GPUI.
use super::*;
use wheel_chat::{ChatLayout, ChatRow, ItemKind, LayoutItem, RowKind};

/// What a transcript row draws in the list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Draw {
    /// The row on its own line.
    Row,
    /// The line of `items[k]`, a work line or a run of calls, drawn at its first row.
    Item(usize),
    /// The edits card of `items[k]`, drawn under the last row of the turn's last line.
    Edits(usize),
}

/// The settings `wheel_chat::ChatLayout` reads.
pub(super) fn is_layout_key(key: &str) -> bool {
    matches!(key, "chat.tools.summary" | "chat.work.summary" | "chat.thinking" | "chat.edits.card" | "chat.edits.shown")
}

fn key_work(id: i64) -> String {
    format!("w{id}")
}
fn key_tool(id: i64) -> String {
    format!("t{id}")
}
fn key_fold(id: i64) -> String {
    format!("k{id}")
}
fn key_all(card: i64) -> String {
    format!("e{card}")
}
fn key_diff(card: i64, path: &str) -> String {
    format!("d{card}:{path}")
}

/// Lay `t`'s rows out again for `column`, after the rows from `changed` on changed (all of them
/// when `replaced`). Returns the first row whose drawing changed, or `usize::MAX`.
pub(super) fn relayout(column: &mut Column, t: &Transcript, layout: ChatLayout, busy: bool, changed: Option<usize>, replaced: bool) -> usize {
    let keep = if replaced { 0 } else { changed.unwrap_or(column.chat.len()).min(column.chat.len()) };
    column.chat.truncate(keep);
    column.chat.extend(t.rows[keep..].iter().map(crate::transcript::Row::chat_row));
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
fn counts_el(added: u32, removed: u32) -> gpui::Div {
    div().flex_none().flex().gap(px(4.)).text_xs()
        .child(div().text_color(rgb(crate::racks::DONE)).child(format!("+{added}")))
        .child(div().text_color(rgb(crate::racks::STOPPED)).child(format!("\u{2212}{removed}")))
}

fn chevron(open: bool) -> gpui::Div {
    div().flex_none().text_size(px(12.)).text_color(rgb(crate::racks::TEXT_TERTIARY)).child(if open { "\u{2304}" } else { "\u{203A}" })
}

/// The lines a changed file shows under its row, removed and added, in the tints the diff uses.
fn diff_lines(changes: &[wheel_chat::DiffLine]) -> gpui::Div {
    let mut col = div().flex().flex_col().rounded(px(6.)).overflow_hidden().font_family("Menlo").text_size(px(12.));
    for line in changes {
        let (mark, tint) = if line.added { ("+ ", 0x34C75924) } else { ("- ", 0xFF453A24) };
        col = col.child(div().w_full().bg(rgba(tint)).text_color(rgb(crate::racks::TEXT_PRIMARY)).child(format!("{mark}{}", line.text)));
    }
    col
}

impl Client {
    /// The layout the `chat.*` settings give `agent`'s space, else the machine's.
    pub(super) fn chat_layout(&self, agent: &str) -> ChatLayout {
        let space = self.agent_place(agent).map(|p| p.0);
        let settings = self.chat_layouts.get(&space).or_else(|| self.chat_layouts.get(&None)).cloned().unwrap_or_default();
        wheel_chat::layout::layout_from_settings(settings)
    }

    fn chat_open(&self, agent: &str, key: &str) -> bool {
        self.chat_open.get(agent).is_some_and(|open| open.contains(key))
    }

    /// Open or close `key` in `agent`'s chat; row `ix` is drawn again, taller or shorter.
    fn toggle_chat_key(&mut self, agent: &str, key: String, ix: usize) {
        let open = self.chat_open.entry(agent.to_owned()).or_default();
        if !open.remove(&key) {
            open.insert(key);
        }
        self.redraw_row(agent, ix);
    }

    fn redraw_row(&mut self, agent: &str, ix: usize) {
        let e = self.earlier_len(agent);
        if let Some(column) = self.columns.get(agent) {
            column.state.remeasure_items(e + ix..e + ix + 1);
        }
        if let Some(rows) = self.row_texts.get_mut().get_mut(agent) {
            rows.split_off(&ix);
        }
    }

    /// A line that opens and closes when pressed.
    fn disclosure(&self, agent: &str, ix: usize, key: String, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let a = agent.to_owned();
        let id = gpui::ElementId::Name(format!("chat-{agent}-{ix}-{key}").into());
        div().id(id).cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
            this.toggle_chat_key(&a, key.clone(), ix);
            cx.stop_propagation();
            cx.notify();
        }))
    }

    /// The elapsed time a finished row or group shows after its words.
    fn span_words(rows: &[ChatRow]) -> Option<String> {
        if rows.iter().any(|r| r.open) {
            return None;
        }
        let start = rows.iter().filter_map(|r| r.started).reduce(f64::min)?;
        let end = rows.iter().filter_map(|r| r.ended).reduce(f64::max)?;
        Some(wheel_chat::format_elapsed((end - start).max(0.)))
    }

    /// One tool call as its line: glyph, words, counts, how long it ran, and a chevron that opens
    /// it onto what the agent sent with it. `indent` draws it inside an opened work line.
    pub(super) fn tool_line(&self, agent: &str, t: &Transcript, ix: usize, texts: &mut Texts, cx: &mut Context<Self>) -> gpui::Div {
        let row = &t.rows[ix];
        let Kind::Tool { id, title, kind, status, content, detail } = &row.kind else { return div() };
        let info = ToolRow::new(title, kind, status, content, detail.as_deref());
        let open = self.chat_open(agent, &key_tool(row.id as i64));
        // HANDOFF.md §4.4: grey glyph, grey text and ›, no background, dots or colour coding.
        let mut line = self.disclosure(agent, ix, key_tool(row.id as i64), cx).h(px(TOOL_ROW)).flex().gap(px(10.)).items_center().text_size(px(14.)).text_color(rgb(crate::racks::TEXT_SECONDARY))
            .child(div().w(px(18.)).flex_none().flex().justify_center().font_family("Menlo").text_size(px(12.)).child(info.glyph))
            // One line, cut with … at the pane's edge, as ToolViews.swift limits it; the figures after it keep their room.
            .child(div().min_w_0().truncate().child(texts.inline("tool", &self.linked_text(agent, &info.label), crate::racks::TEXT_SECONDARY)));
        if let (Some(a), Some(r)) = (info.added, info.removed) {
            line = line.child(counts_el(a as u32, r as u32));
        }
        // A call that failed or is still waiting says so in words; a finished one says nothing.
        if status != "completed" {
            line = line.child(div().flex_none().text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(status.clone()));
        }
        if let Some(reason) = info.reason {
            line = line.child(div().text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(reason));
        }
        if let Some(took) = Self::span_words(std::slice::from_ref(&row.chat_row())) {
            line = line.child(div().flex_none().text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(took));
        }
        // A call that started a background task still running reads `● running m:ss`.
        if let Some(task) = t.footer.as_ref().and_then(|f| crate::running::marked(&f.tasks, id)) {
            let now = settings::now_ms();
            line = line.child(div().text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(crate::running::mark_text(task, now)));
        }
        let line = line.child(chevron(open));
        if !open {
            return div().child(line);
        }
        div().flex().flex_col().child(line).child(self.tool_detail(detail.as_deref().unwrap_or(title), row.chat_row()))
    }

    /// What an opened call carries: the full call, and the agent's text and diffs.
    fn tool_detail(&self, input: &str, row: ChatRow) -> gpui::Div {
        let caption = |text: &str| div().text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(text.to_owned());
        let mut card = div().ml(px(20.)).mt_1().p(px(10.)).flex().flex_col().gap(px(8.)).rounded(px(8.)).bg(rgb(crate::racks::SURFACE_CARD))
            .child(div().flex().flex_col().gap(px(3.)).child(caption("Input")).child(div().font_family("Menlo").text_size(px(12.)).text_color(rgb(crate::racks::TEXT_PRIMARY)).child(input.to_owned())));
        let RowKind::Tool { content, .. } = &row.kind else { return card };
        if content.is_empty() {
            return card;
        }
        let mut output = div().flex().flex_col().gap(px(8.)).child(caption("Output"));
        for part in content {
            if let wheel_chat::ToolPart::Text { text } = part {
                output = output.child(div().text_size(px(13.)).text_color(rgb(crate::racks::TEXT_SECONDARY)).child(text.clone()));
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
    pub(super) fn thought_el(&self, agent: &str, t: &Transcript, ix: usize, texts: &mut Texts, cx: &mut Context<Self>) -> gpui::Div {
        let row = &t.rows[ix];
        let Kind::Thought(text) = &row.kind else { return div() };
        let live = self.columns.get(agent).is_some_and(|c| c.layout.thinking == wheel_chat::Thinking::Live);
        let open = self.chat_open(agent, &key_tool(row.id as i64));
        let streaming = row.open && live;
        let words = wheel_chat::words::thought_words(row.chat_row(), settings::now_ms() as f64 / 1000.);
        let line = self.disclosure(agent, ix, key_tool(row.id as i64), cx).h(px(TOOL_ROW)).flex().gap(px(10.)).items_center().text_size(px(14.)).text_color(rgb(crate::racks::TEXT_SECONDARY))
            .child(div().w(px(18.)).flex_none().flex().justify_center().font_family("Menlo").text_size(px(12.)).child("\u{25CC}"))
            .child(div().min_w_0().truncate().child(words))
            .child(chevron(open || streaming));
        let mut el = div().flex().flex_col().child(line);
        if open || streaming {
            let shown = if open || !row.open { text.clone() } else { tail(text) };
            el = el.child(div().pl(px(28.)).text_color(rgb(crate::racks::TEXT_TERTIARY)).child(texts.inline("thought", &self.linked_text(agent, &shown), crate::racks::TEXT_TERTIARY)));
        }
        el
    }

    /// A work line or a run of calls: its words, the lines its calls changed, a chevron; opened,
    /// its calls, with each stretch of one kind folded into one line.
    pub(super) fn work_el(&self, agent: &str, t: &Transcript, ix: usize, k: usize, texts: &mut Texts, cx: &mut Context<Self>) -> gpui::Div {
        let Some(column) = self.columns.get(agent) else { return div() };
        let item = &column.items[k];
        let rows: Vec<ChatRow> = item.rows.iter().map(|&i| column.chat[i as usize].clone()).collect();
        let key = key_work(rows[0].id);
        let open = self.chat_open(agent, &key);
        let running = rows.iter().any(|r| r.open);
        let words = match item.kind {
            ItemKind::Work => wheel_chat::words::work_line_words(rows.clone(), item.turn, column.layout.work_summary),
            _ => wheel_chat::words::run_line_words(rows.clone()),
        };
        let mut head = self.disclosure(agent, ix, key, cx).h(px(TOOL_ROW)).flex().gap(px(10.)).items_center().text_size(px(14.)).text_color(rgb(crate::racks::TEXT_SECONDARY))
            .child(div().w(px(18.)).flex_none().flex().justify_center().font_family("Menlo").text_size(px(12.)).child(if running { "\u{25CC}" } else { "\u{2692}" }))
            .child(div().min_w_0().truncate().child(words));
        if !running {
            let total = wheel_chat::edits::edit_totals(rows.clone());
            if total.added + total.removed > 0 {
                head = head.child(counts_el(total.added, total.removed));
            }
        }
        if item.kind != ItemKind::Work || running {
            if let Some(took) = Self::span_words(&rows) {
                head = head.child(div().flex_none().text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(took));
            }
        }
        let head = head.child(chevron(open));
        if !open {
            return div().child(head);
        }
        let mut body = div().pl(px(20.)).flex().flex_col();
        for entry in wheel_chat::words::work_entries(rows.clone()) {
            if entry.kind.is_none() {
                body = body.child(self.sub_row(agent, t, item.rows[entry.rows[0] as usize] as usize, texts, cx));
                continue;
            }
            let calls: Vec<usize> = entry.rows.iter().map(|&r| item.rows[r as usize] as usize).collect();
            body = body.child(self.fold_el(agent, t, ix, &calls, &entry.words, texts, cx));
        }
        div().flex().flex_col().child(head).child(body)
    }

    /// A call or thought inside an opened line.
    fn sub_row(&self, agent: &str, t: &Transcript, i: usize, texts: &mut Texts, cx: &mut Context<Self>) -> gpui::Div {
        match &t.rows[i].kind {
            Kind::Thought(_) => self.thought_el(agent, t, i, texts, cx),
            _ => self.tool_line(agent, t, i, texts, cx),
        }
    }

    /// Consecutive calls of one kind as one line (`Read files 3`) that opens onto each call.
    fn fold_el(&self, agent: &str, t: &Transcript, host: usize, calls: &[usize], words: &str, texts: &mut Texts, cx: &mut Context<Self>) -> gpui::Div {
        let Some(column) = self.columns.get(agent) else { return div() };
        let rows: Vec<ChatRow> = calls.iter().map(|&i| column.chat[i].clone()).collect();
        let key = key_fold(rows[0].id);
        let open = self.chat_open(agent, &key);
        let total = wheel_chat::edits::edit_totals(rows.clone());
        let mut head = self.disclosure(agent, host, key, cx).h(px(TOOL_ROW)).flex().gap(px(10.)).items_center().text_size(px(14.)).text_color(rgb(crate::racks::TEXT_SECONDARY))
            .child(div().w(px(18.)).flex_none().flex().justify_center().font_family("Menlo").text_size(px(12.)).child("\u{2692}"))
            .child(div().min_w_0().truncate().child(words.to_owned()));
        if total.added + total.removed > 0 {
            head = head.child(counts_el(total.added, total.removed));
        }
        if let Some(took) = Self::span_words(&rows) {
            head = head.child(div().flex_none().text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(took));
        }
        let head = head.child(chevron(open));
        if !open {
            return div().child(head);
        }
        let mut body = div().pl(px(20.)).flex().flex_col();
        for &i in calls {
            body = body.child(self.tool_line(agent, t, i, texts, cx));
        }
        div().flex().flex_col().child(head).child(body)
    }

    /// The card that ends a turn which edited files: how many, the lines added and removed, and a
    /// row per file that opens its diff. It lists `chat.edits.shown` files and folds the rest behind
    /// a `… 17 more files` row that lists them all and reads `Show fewer` after.
    pub(super) fn edits_el(&self, agent: &str, ix: usize, k: usize, cx: &mut Context<Self>) -> gpui::Div {
        let Some(column) = self.columns.get(agent) else { return div() };
        let item: &LayoutItem = &column.items[k];
        let rows: Vec<ChatRow> = item.rows.iter().map(|&i| column.chat[i as usize].clone()).collect();
        let card_id = rows[0].id;
        let listed_all = self.chat_open(agent, &key_all(card_id));
        let card = wheel_chat::edits::edits_summary(rows, column.layout.edits_shown, listed_all);
        let any_open = card.files.iter().any(|f| self.chat_open(agent, &key_diff(card_id, &f.path)));
        let link = |text: String| div().text_size(px(14.)).text_color(rgb(crate::racks::ACCENT)).child(text);
        let mut header = div().flex().items_center().gap(px(8.)).text_size(px(14.))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgb(crate::racks::TEXT_PRIMARY)).child(card.title.clone()))
            .child(counts_el(card.added, card.removed))
            .child(div().flex_1());
        if any_open {
            let a = agent.to_owned();
            let id = gpui::ElementId::Name(format!("edits-collapse-{agent}-{card_id}").into());
            header = header.child(div().id(id).cursor_pointer().child(link("Collapse all".into())).on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                let prefix = format!("d{card_id}:");
                if let Some(open) = this.chat_open.get_mut(&a) {
                    open.retain(|key| !key.starts_with(&prefix));
                }
                this.redraw_row(&a, ix);
                cx.stop_propagation();
                cx.notify();
            })));
        }
        let mut el = div().mt(px(8.)).p(px(10.)).flex().flex_col().gap(px(8.)).rounded(px(10.)).bg(rgb(crate::racks::SURFACE_CARD)).child(header);
        for file in card.files.iter().take(card.listed as usize) {
            let key = key_diff(card_id, &file.path);
            let open = self.chat_open(agent, &key);
            let row = self.disclosure(agent, ix, key, cx).flex().items_center().gap(px(8.))
                .child(div().min_w_0().flex_1().truncate().font_family("Menlo").text_size(px(12.)).text_color(rgb(crate::racks::ACCENT)).child(file.path.clone()))
                .child(counts_el(file.added, file.removed))
                .child(chevron(open));
            el = el.child(row);
            if open {
                el = el.child(diff_lines(&file.changes));
            }
        }
        if let Some(rest) = &card.rest {
            el = el.child(self.disclosure(agent, ix, key_all(card_id), cx).flex().items_center().gap(px(8.))
                .child(div().flex_1().child(link(rest.words.clone()))).child(counts_el(rest.added, rest.removed)));
        } else if card.show_fewer {
            el = el.child(self.disclosure(agent, ix, key_all(card_id), cx).child(link("Show fewer".into())));
        }
        el
    }

    /// `agent`'s chat as the library lays it out, for `GET /state`: each line's kind, the rows it
    /// stands for and its words.
    pub(super) fn chat_lines_json(&self) -> serde_json::Value {
        let now = settings::now_ms() as f64 / 1000.;
        self.columns.iter().map(|(agent, column)| {
            let lines = wheel_chat::chat_lines(column.chat.clone(), column.layout, column.busy, now);
            (agent.clone(), serde_json::to_value(lines).unwrap_or_default())
        }).collect::<serde_json::Map<_, _>>().into()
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
    fn a_thought_streaming_shows_its_newest_400_characters_cut_at_a_word() {
        assert_eq!(tail("short"), "short");
        let long = format!("{} {}", "a".repeat(500), "tail words here");
        let shown = tail(&long);
        assert!(shown.starts_with('\u{2026}') && shown.ends_with("tail words here") && shown.chars().count() <= 402, "{shown}");
    }
}
