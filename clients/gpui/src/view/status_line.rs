//! The line under an agent's composer and the usage strip in the window's bottom row (ADR-0035),
//! drawn from what [`wheel_chat::status_line`] says they hold.

use super::*;
use super::settings::{DIM, TEXT, click};
use super::title::{now_unix, text_width};
use serde_json::{Value, json};
use wheel_chat::status_line::{Board, FooterFacts, FooterItem, FooterPress, MORE_HELP, StripEntry, StripLine, TRACK, footer_items, usage_strip};

const FOOTER_SIZE: f32 = 12.;
const ITEM_GAP: f32 = 10.;
const ICON_GAP: f32 = 4.;
// A footer item's height: the row's line sits at the top of the zone.
const ITEM_H: f32 = 15.;
const ORANGE: u32 = crate::racks::NEEDS_YOU;
const STRIP_SIZE: f32 = 11.;
const PLAN_SIZE: f32 = 10.;
const BAR_W: f32 = 36.;
const BAR_H: f32 = 4.;
const PCT_W: f32 = 30.;
const PACE_W: f32 = 26.;
const LINE_GAP: f32 = 4.;
/// A divider with the room around it.
const DIVIDER_W: f32 = 11.;
/// The room the `+N` takes.
const MORE_W: f32 = 30.;

impl Client {
    /// The strip's age and countdowns move a minute at a time; draw again as the minute turns.
    pub(super) fn tick_usage_strip(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut minute = now_unix() as i64 / 60;
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(10)).await;
                let now = now_unix() as i64 / 60;
                if now == minute {
                    continue;
                }
                minute = now;
                let ticked = this.update(cx, |this, cx| {
                    if this.strip_drawn.is_some() {
                        cx.notify();
                    }
                });
                if ticked.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// The built-in footer of agent `agent` in pane `pane`, `width` wide: as many whole items as
    /// fit, in the order `chat.footer.items` says, and `…` for the rest.
    pub(super) fn footer_items_row(&mut self, pane: &str, agent: &str, harness: &str, width: f32, height: f32, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let items = self.footer_entries(pane, agent, harness);
        let measure = |item: &FooterItem| text_width(window, &item.text, FOOTER_SIZE).ceil() + if item.icon.is_some() { FOOTER_SIZE + ICON_GAP } else { 0. };
        let more_w = text_width(window, "…", FOOTER_SIZE).ceil();
        let mut used = 0.;
        let mut fit = 0;
        for (i, item) in items.iter().enumerate() {
            let need = measure(item) + if i > 0 { ITEM_GAP } else { 0. };
            let more = if i + 1 < items.len() { ITEM_GAP + more_w } else { 0. };
            if used + need + more > width {
                break;
            }
            used += need;
            fit += 1;
        }
        let mut drawn: Vec<String> = items.iter().take(fit).map(|i| i.text.clone()).collect();
        let mut row = div().h(px(height)).flex().items_start().gap(px(ITEM_GAP)).overflow_hidden().whitespace_nowrap().text_size(px(FOOTER_SIZE)).text_color(rgb(crate::racks::TEXT_SECONDARY));
        for item in items.iter().take(fit) {
            row = row.child(self.footer_item(agent, item, cx));
        }
        if fit < items.len() {
            drawn.push("…".into());
            row = row.child(div().id(gpui::ElementId::Name(format!("footer-more-{agent}").into())).flex_none().h(px(ITEM_H)).flex().items_center().tooltip(crate::tooltip::tip(MORE_HELP)).child("…"));
        }
        self.footer_drawn.insert(agent.to_owned(), drawn);
        row
    }

    fn footer_item(&self, agent: &str, item: &FooterItem, cx: &mut Context<Self>) -> gpui::AnyElement {
        let id = format!("footer:{}", item.id);
        let element = div().id(gpui::ElementId::Name(format!("{id}-{agent}").into())).relative().flex().flex_none().items_center().gap(px(ICON_GAP)).h(px(ITEM_H))
            .tooltip(crate::tooltip::tip(&item.help))
            .children(item.icon.as_deref().and_then(|icon| self.symbol(icon, FOOTER_SIZE, crate::racks::TEXT_SECONDARY)))
            .child(item.text.clone())
            .child(recorded(agent, &id, &self.controls));
        let Some(press) = item.press.clone() else { return element.into_any_element() };
        element.cursor_pointer().rounded(px(4.)).hover(|s| s.bg(rgb(crate::racks::SURFACE_RAISED)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                this.press_footer(&press, cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .into_any_element()
    }

    fn footer_entries(&self, pane: &str, agent: &str, harness: &str) -> Vec<FooterItem> {
        let Some(footer) = self.transcripts.get(agent).and_then(|t| t.footer.as_ref()) else { return vec![] };
        let Some(space) = self.spaces.iter().find(|s| s.all().any(|l| l.id == pane)) else { return vec![] };
        let items = self.footer_items.get(&Some(space.id.clone())).or_else(|| self.footer_items.get(&None)).map_or("", String::as_str);
        let count = |kind| footer.tasks.iter().filter(|t| t.kind == kind).count() as u32;
        let facts = FooterFacts {
            items: items.split(',').map(str::trim).filter(|i| !i.is_empty()).map(str::to_owned).collect(),
            harness: harness.to_owned(),
            directory: footer.directory.clone(),
            user_home: footer.user_home.clone(),
            branch: footer.branch.clone(),
            added: footer.added,
            removed: footer.removed,
            shells: count(wheel_proto::TaskKind::Shell),
            agents: count(wheel_proto::TaskKind::Agent),
            profile: footer.profile.clone(),
            billing: footer.billing.clone(),
        };
        footer_items(&facts)
    }

    /// Press the footer item `id` of the agent in pane `pane`, as a click on it does.
    pub fn press_footer_item(&mut self, pane: &str, id: &str, cx: &mut Context<Self>) -> bool {
        let Some(leaf) = self.spaces.iter().flat_map(|s| s.all()).find(|l| l.id == pane) else { return false };
        let (Some(agent), harness) = (leaf.agent.clone(), leaf.harness.clone().unwrap_or_default()) else { return false };
        let Some(press) = self.footer_entries(pane, &agent, &harness).into_iter().find(|i| i.id == id).and_then(|i| i.press) else { return false };
        self.press_footer(&press, cx);
        true
    }

    fn press_footer(&mut self, press: &FooterPress, cx: &mut Context<Self>) {
        match press {
            FooterPress::Copy { text } => {
                self.log(format!("footer: copied {text}"));
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
            }
            FooterPress::Reveal { path } => {
                let mut record = json!({ "file": path });
                self.open_wheeld_file(super::open_file::FileAt::Path(path.clone()), super::open_file::How::Reveal, &mut record, cx);
                self.log(format!("footer reveal: {record}"));
            }
        }
    }

    /// Whether the bottom row's `strip.artifact` names the strip drawn here.
    pub(super) fn draws_builtin_strip(&self) -> bool {
        let setting = self.space_id.as_ref().and_then(|s| self.strip_artifacts.get(&Some(s.clone()))).or_else(|| self.strip_artifacts.get(&None));
        setting.is_none_or(String::is_empty)
    }

    /// Every login's entry as the strip draws it, those past the window's width included, each
    /// with the agent and account it is for.
    pub(super) fn usage_strip_json(&self) -> Vec<Value> {
        let board = &self.settings.usage;
        let of = |id: &str| board.agents.iter().find_map(|a| {
            if id == format!("note-{}", a.id) {
                return Some((a.id.clone(), Value::Null));
            }
            a.accounts.iter().find(|c| id == format!("{}-{}", a.id, c.id)).map(|c| (a.id.clone(), json!(c.name)))
        });
        usage_strip(&Board::from(board), now_unix() as i64).entries.iter().map(|e| {
            let mut entry = entry_json(e);
            let (agent, account) = of(&e.id).unwrap_or_default();
            (entry["agent"], entry["account"]) = (json!(agent), account);
            entry
        }).collect()
    }

    /// The usage strip, `width` wide: the machine's name, `usage ↻ age`, then the logins that fit and `+N`.
    pub(super) fn usage_strip_row(&mut self, width: f32, height: f32, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let mut board = Board::from(&self.settings.usage);
        board.reading |= self.usage_refreshing;
        let strip = usage_strip(&board, now_unix() as i64);
        let machine = self.settings.host.as_ref().map(|h| h.name.clone()).unwrap_or_default();
        let w = |text: &str, size: f32| text_width(window, text, size).ceil();
        let glyph = if strip.reading { "arrow.triangle.2.circlepath" } else { "arrow.clockwise" };
        let usage_w = 112.;
        let mut row = div().relative().w(px(width)).h(px(height)).flex().items_center().gap(px(LINE_GAP)).overflow_hidden().whitespace_nowrap().text_size(px(STRIP_SIZE)).text_color(rgb(TEXT))
            .child(div().flex_none().px(px(3.)).child(machine.clone()))
            .child(div().id("usage-refresh").relative().flex().flex_none().items_center().gap(px(LINE_GAP)).w(px(usage_w)).h(px(height - 4.)).rounded(px(4.)).cursor_pointer()
                .hover(|s| s.bg(rgb(crate::racks::SURFACE_RAISED)))
                .tooltip(crate::tooltip::tip(&format!("Read every login on {machine} now")))
                .child(div().text_color(rgb(DIM)).child("usage"))
                .children(self.symbol(glyph, STRIP_SIZE, crate::racks::TEXT_SECONDARY))
                .child(div().text_color(rgb(if strip.stale { ORANGE } else { DIM })).child(strip.age.clone()))
                .child(recorded("row", "usage-refresh", &self.controls))
                .on_mouse_down(MouseButton::Left, click(cx, |this| this.refresh_usage(false))));

        let sizes: Vec<(f32, f32, f32)> = strip.entries.iter().map(|e| {
            let names = w(&e.top, STRIP_SIZE).max(e.bottom.as_deref().map_or(0., |b| w(b, PLAN_SIZE)));
            let label = e.lines.iter().map(|l| w(&l.label, STRIP_SIZE)).fold(0., f32::max);
            let lines = e.lines.iter().map(|l| label + BAR_W + PCT_W + PACE_W + w(&l.countdown, STRIP_SIZE) + 4. * LINE_GAP).fold(0., f32::max);
            let rest = match &e.warn {
                Some(warn) => 8. + w(warn, STRIP_SIZE),
                None if lines > 0. => 8. + lines,
                None => 0.,
            };
            (names, label, names + rest)
        }).collect();
        let room = width - w(&machine, STRIP_SIZE) - 6. - usage_w - 2. * LINE_GAP;
        let mut used = 0.;
        let mut fit = 0;
        for (i, (_, _, total)) in sizes.iter().enumerate() {
            let need = total + LINE_GAP + if i > 0 { DIVIDER_W + LINE_GAP } else { 0. };
            let more = if i + 1 < sizes.len() { MORE_W } else { 0. };
            if i > 0 && used + need + more > room {
                break;
            }
            used += need;
            fit += 1;
        }
        for (i, (entry, (names, label, _))) in strip.entries.iter().zip(&sizes).take(fit).enumerate() {
            if i > 0 {
                row = row.child(div().flex_none().w(px(DIVIDER_W)).flex().justify_center().child(div().w(px(1.)).h(px(20.)).bg(rgb(crate::racks::LINE_DIVIDER))));
            }
            row = row.child(strip_entry(entry, *names, *label));
        }
        let more = strip.entries.len() - fit;
        if more > 0 {
            row = row.child(div().flex_none().text_color(rgb(DIM)).child(format!("+{more}")));
        }
        self.strip_drawn = Some(json!({
            "machine": machine, "age": strip.age, "stale": strip.stale, "reading": strip.reading, "more": more,
            "entries": strip.entries.iter().take(fit).map(entry_json).collect::<Vec<_>>(),
        }));
        row
    }
}

fn entry_json(e: &StripEntry) -> Value {
    json!({
        "id": e.id, "top": e.top, "bottom": e.bottom, "note": e.note, "warn": e.warn,
        "lines": e.lines.iter().map(|l| json!({"label": l.label, "pct": l.pct, "pace": l.pace, "hot": l.hot, "countdown": l.countdown, "color": format!("#{:06x}", l.color), "tick": l.tick.is_some()})).collect::<Vec<_>>(),
    })
}

/// One entry of the strip: the login's name over its plan, then its windows or why it has none.
fn strip_entry(e: &StripEntry, names: f32, label: f32) -> gpui::Div {
    let column = div().flex().flex_col().flex_none().w(px(names))
        .child(div().h(px(14.)).text_color(rgb(if e.note { DIM } else { TEXT })).child(e.top.clone()))
        .children(e.bottom.clone().map(|b| div().h(px(13.)).text_size(px(PLAN_SIZE)).text_color(rgb(DIM)).child(b)));
    let entry = div().flex().flex_none().items_center().gap(px(8.)).child(column);
    match &e.warn {
        Some(warn) => entry.child(div().flex_none().text_color(rgb(ORANGE)).child(warn.clone())),
        None if e.lines.is_empty() => entry,
        None => entry.child(div().flex().flex_col().flex_none().children(e.lines.iter().map(|l| strip_line(l, label)))),
    }
}

fn strip_line(l: &StripLine, label: f32) -> gpui::Div {
    // The drawing sits inside a faint backing, scaled to leave 5 pt at each end.
    let k = (BAR_W - 10.) / BAR_W;
    let top = 3. - BAR_H * k / 2.;
    let fill = (l.fill as f32 * BAR_W).max(BAR_H) * k;
    let drawn = |w: f32, color: u32| div().absolute().left(px(4.)).top(px(top)).w(px(w)).h(px(BAR_H * k)).rounded(px(2. * k)).bg(rgb(color));
    let mut bar = div().relative().flex_none().w(px(BAR_W)).h(px(BAR_H + 4.)).rounded(px(4.))
        .bg(rgba(crate::racks::BAR_BACKING_RGBA)).border_1().border_color(rgb(crate::racks::BAR_BACKING_BORDER))
        .child(drawn(BAR_W * k, TRACK))
        .child(drawn(fill, l.color));
    if let Some(tick) = l.tick {
        bar = bar.child(div().absolute().left(px(4. + tick as f32 * (BAR_W - 1.) * k)).top(px(3. - (BAR_H + 4.) * k / 2.)).w(px(k)).h(px((BAR_H + 4.) * k)).bg(rgb(crate::racks::ON_ACCENT)));
    }
    div().flex().items_center().gap(px(LINE_GAP)).h(px(12.))
        .child(div().flex_none().w(px(label)).text_color(rgb(DIM)).child(l.label.clone()))
        .child(bar)
        .child(div().flex().flex_none().justify_end().w(px(PCT_W)).child(l.pct.clone()))
        .child(div().flex().flex_none().justify_end().w(px(PACE_W)).text_color(rgb(if l.hot { ORANGE } else { DIM })).child(l.pace.clone()))
        .child(div().flex_none().text_color(rgb(DIM)).child(l.countdown.clone()))
}
