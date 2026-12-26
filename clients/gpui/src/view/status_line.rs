//! The line under an agent's composer and the usage strip in the window's bottom row (ADR-0035),
//! drawn from what [`wheel_chat::status_line`] says they hold.

use super::*;
use super::settings::{DIM, TEXT};
use super::title::{now_unix, text_width};
use serde_json::{Value, json};
use wheel_chat::status_line::{Board, FooterFacts, MORE_HELP, TRACK, footer_items, usage_strip};
use wheel_chat::{Item, ItemAlign, ItemBody, ItemPress, parse_items};

const FOOTER_SIZE: f32 = 12.;
const ITEM_GAP: f32 = 10.;
const ICON_GAP: f32 = 4.;
// A footer item's height: the row's line sits at the top of the zone.
const ITEM_H: f32 = 15.;
const ORANGE: u32 = crate::racks::NEEDS_YOU;
const STRIP_SIZE: f32 = 11.;
const BAR_W: f32 = 36.;
const BAR_H: f32 = 4.;
const LINE_GAP: f32 = 4.;
/// A divider with the room around it.
const DIVIDER_W: f32 = 11.;
/// The room the `+N` takes.
const MORE_W: f32 = 30.;

/// Where a line of items is drawn, which sets what an item that names no size or colour takes.
#[derive(Clone, Copy)]
struct Place<'a> {
    /// The controls' scope: the agent's name, or `row`.
    scope: &'a str,
    size: f32,
    text: u32,
    /// Between an item's parts when it names no gap.
    gap: f32,
}

fn colour(named: Option<&str>, place: Place) -> u32 {
    match named {
        Some("primary") => TEXT,
        Some("secondary") => DIM,
        Some("green") => 0x32d74b,
        Some("orange") => ORANGE,
        Some("red") => 0xff453a,
        Some("blue") => 0x0a84ff,
        Some(hex) => hex.strip_prefix('#').filter(|h| h.len() == 6).and_then(|h| u32::from_str_radix(h, 16).ok()).unwrap_or(place.text),
        None => place.text,
    }
}

/// How wide `item` draws.
fn width_of(item: &Item, place: Place, window: &Window) -> f32 {
    let row = |items: &[Item], gap: f32| items.iter().map(|i| width_of(i, place, window)).sum::<f32>() + gap * items.len().saturating_sub(1) as f32;
    let body = match &item.body {
        ItemBody::Text { text, icon, size, .. } => {
            let size = size.map_or(place.size, |s| s as f32);
            let words = if text.is_empty() { 0. } else { text_width(window, text, size).ceil() };
            words + icon.as_ref().map_or(0., |_| size + if text.is_empty() { 0. } else { ICON_GAP })
        }
        ItemBody::Row { items, gap } => row(items, gap.map_or(place.gap, |g| g as f32)),
        ItemBody::Column { items, .. } => items.iter().map(|i| width_of(i, place, window)).fold(0., f32::max),
        ItemBody::Grid { rows, gap } => {
            let columns = column_widths(rows, place, window);
            columns.iter().sum::<f32>() + gap.map_or(place.gap, |g| g as f32) * columns.len().saturating_sub(1) as f32
        }
        ItemBody::Bar { .. } => BAR_W,
        ItemBody::Divider => DIVIDER_W,
    };
    body.max(item.width.map_or(0., |w| w as f32)) + 2. * item.pad.map_or(0., |p| p as f32)
}

fn column_widths(rows: &[Vec<Item>], place: Place, window: &Window) -> Vec<f32> {
    let mut widths: Vec<f32> = vec![];
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            let w = width_of(cell, place, window);
            match widths.get_mut(i) {
                Some(widest) => *widest = widest.max(w),
                None => widths.push(w),
            }
        }
    }
    widths
}

/// The items of `items` that fit in `width`, in order.
fn fitting(items: &[Item], place: Place, width: f32, gap: f32, more_w: f32, window: &Window) -> Vec<Item> {
    let sizes: Vec<(f32, bool)> = items.iter().map(|i| (width_of(i, place, window), i.keep)).collect();
    let mut shown: Vec<Item> = vec![];
    for i in fitting_at(&sizes, width, gap, more_w) {
        // A divider with nothing after it is not drawn.
        if items[i].body == ItemBody::Divider && shown.last().is_some_and(|l| l.body == ItemBody::Divider) {
            shown.pop();
        }
        shown.push(items[i].clone());
    }
    while shown.last().is_some_and(|l| l.body == ItemBody::Divider) {
        shown.pop();
    }
    shown
}

/// Which of the `(width, keep)` items fit, with room for the mark that stands for the rest: every
/// kept one, then the others in order until one does not fit.
fn fitting_at(items: &[(f32, bool)], width: f32, gap: f32, more_w: f32) -> Vec<usize> {
    let kept: f32 = items.iter().filter(|i| i.1).map(|i| i.0 + gap).sum();
    let all: f32 = items.iter().map(|i| i.0 + gap).sum();
    // Room for the mark is only set aside when something will be left out.
    let room = if all - gap <= width { width + gap } else { width - more_w };
    let mut used = kept;
    let mut open = true;
    let mut fit = vec![];
    for (i, (w, keep)) in items.iter().enumerate() {
        if !keep {
            open = open && used + w + gap <= room;
            if !open {
                continue;
            }
            used += w + gap;
        }
        fit.push(i);
    }
    fit
}

/// What an item says, for the state query: its text and its parts' texts.
fn item_json(item: &Item) -> Value {
    let all = |items: &[Item]| items.iter().map(item_json).collect::<Vec<_>>();
    let mut value = match &item.body {
        ItemBody::Text { text, icon, color, .. } => json!({ "text": text, "icon": icon, "color": color }),
        ItemBody::Row { items, .. } => json!({ "row": all(items) }),
        ItemBody::Column { items, .. } => json!({ "column": all(items) }),
        ItemBody::Grid { rows, .. } => json!({ "grid": rows.iter().map(|r| all(r)).collect::<Vec<_>>() }),
        ItemBody::Bar { fill, color, tick } => json!({ "bar": fill, "color": color, "tick": tick }),
        ItemBody::Divider => json!({ "divider": true }),
    };
    value["id"] = json!(item.id);
    value["press"] = json!(item.press);
    value["tooltip"] = json!(item.tooltip);
    value
}

fn find<'a>(items: &'a [Item], id: &str) -> Option<&'a Item> {
    items.iter().find_map(|item| {
        if item.id == id {
            return Some(item);
        }
        match &item.body {
            ItemBody::Row { items, .. } | ItemBody::Column { items, .. } => find(items, id),
            ItemBody::Grid { rows, .. } => rows.iter().find_map(|r| find(r, id)),
            _ => None,
        }
    })
}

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

    /// The footer of agent `agent` in pane `pane`, `width` wide: as many whole items as fit,
    /// and `…` for the rest.
    pub(super) fn footer_items_row(&mut self, pane: &str, agent: &str, harness: &str, width: f32, height: f32, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let items = self.footer_entries(pane, agent, harness);
        let place = Place { scope: agent, size: FOOTER_SIZE, text: crate::racks::TEXT_SECONDARY, gap: ICON_GAP };
        let more_w = text_width(window, "…", FOOTER_SIZE).ceil();
        let shown = fitting(&items, place, width, ITEM_GAP, more_w, window);
        let mut row = div().h(px(height)).flex().items_start().gap(px(ITEM_GAP)).overflow_hidden().whitespace_nowrap().text_size(px(FOOTER_SIZE)).text_color(rgb(crate::racks::TEXT_SECONDARY));
        for item in &shown {
            row = row.child(self.draw_item(item, place, "footer", window, cx));
        }
        let mut drawn: Vec<Value> = shown.iter().map(item_json).collect();
        if shown.iter().filter(|i| i.body != ItemBody::Divider).count() < items.iter().filter(|i| i.body != ItemBody::Divider).count() {
            drawn.push(json!({ "text": "…" }));
            row = row.child(div().id(gpui::ElementId::Name(format!("footer-more-{agent}").into())).flex_none().h(px(ITEM_H)).flex().items_center().tooltip(crate::tooltip::tip(MORE_HELP)).child("…"));
        }
        self.footer_drawn.insert(agent.to_owned(), drawn);
        row
    }

    /// One item and all it holds. An item with a tooltip or a press is a control named
    /// `<prefix>:<id>` that a check can point at.
    fn draw_item(&self, item: &Item, place: Place, prefix: &str, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let element = match &item.body {
            ItemBody::Text { text, icon, color, size, align } => {
                let size = size.map_or(place.size, |s| s as f32);
                let colour = colour(color.as_deref(), place);
                div().flex().items_center().gap(px(ICON_GAP)).h(px(size + 3.)).text_size(px(size)).text_color(rgb(colour))
                    .when(*align == Some(ItemAlign::Trailing), |d| d.justify_end())
                    .children(icon.as_deref().and_then(|icon| self.symbol(icon, size, colour)))
                    .when(!text.is_empty(), |d| d.child(text.clone()))
            }
            ItemBody::Row { items, gap } => div().flex().items_center().gap(px(gap.map_or(place.gap, |g| g as f32)))
                .children(items.iter().map(|i| self.draw_item(i, place, prefix, window, cx)).collect::<Vec<_>>()),
            ItemBody::Column { items, gap } => div().flex().flex_col().justify_center().gap(px(gap.map_or(0., |g| g as f32)))
                .children(items.iter().map(|i| self.draw_item(i, place, prefix, window, cx)).collect::<Vec<_>>()),
            ItemBody::Grid { rows, gap } => {
                let widths = column_widths(rows, place, window);
                let gap = gap.map_or(place.gap, |g| g as f32);
                let mut grid = div().flex().flex_col().justify_center();
                for row in rows {
                    let mut line = div().flex().items_center().gap(px(gap)).h(px(12.));
                    for (cell, w) in row.iter().zip(&widths) {
                        let drawn = self.draw_item(cell, place, prefix, window, cx);
                        line = line.child(div().flex().flex_col().flex_none().w(px(*w)).child(drawn));
                    }
                    grid = grid.child(line);
                }
                grid
            }
            ItemBody::Bar { fill, color, tick } => meter_bar(*fill as f32, colour(color.as_deref(), place), tick.map(|t| t as f32)),
            ItemBody::Divider => div().w(px(DIVIDER_W)).flex().justify_center().child(div().w(px(1.)).h(px(20.)).bg(rgb(crate::racks::LINE_DIVIDER))),
        };
        let element = element
            .when_some(item.width, |d, w| d.min_w(px(w as f32)))
            .when_some(item.pad, |d, p| d.px(px(p as f32)));
        // Only what can be pointed at is a control: a grid's cells repeat their ids on every line.
        if item.press.is_none() && item.tooltip.is_none() {
            return element.flex_none().into_any_element();
        }
        let id = format!("{prefix}:{}", item.id);
        let element = element.id(gpui::ElementId::Name(format!("{id}-{}", place.scope).into())).relative().flex_none()
            .when_some(item.tooltip.as_deref(), |d, help| d.tooltip(crate::tooltip::tip(help)))
            .child(recorded(place.scope, &id, &self.controls));
        let Some(press) = item.press.clone() else { return element.into_any_element() };
        let scope = place.scope.to_owned();
        element.cursor_pointer().rounded(px(4.)).hover(|s| s.bg(rgb(crate::racks::SURFACE_RAISED)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                this.press_item(&scope, &press, super::links::held(&e.modifiers), cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .into_any_element()
    }

    fn footer_entries(&self, pane: &str, agent: &str, harness: &str) -> Vec<Item> {
        let Some(footer) = self.transcripts.get(agent).and_then(|t| t.footer.as_ref()) else { return vec![] };
        if let Some(document) = footer.items.as_deref() {
            return parse_items(document);
        }
        let Some(space) = self.spaces.iter().find(|s| s.all().any(|l| l.id == pane)) else { return vec![] };
        // A plugin's footer that has given nothing yet draws nothing.
        if self.footer_artifacts.get(&Some(space.id.clone())).or_else(|| self.footer_artifacts.get(&None)).is_some_and(|s| !s.is_empty()) {
            return vec![];
        }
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

    /// Press the bottom row's item `id`, as a click on it does.
    pub fn press_strip_item(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let Some(press) = self.strip_items().and_then(|items| find(&items, id).and_then(|i| i.press.clone())) else { return false };
        self.press_item("row", &press, Default::default(), cx);
        true
    }

    /// Press the footer item `id` of the agent in pane `pane`, as a click on it does.
    pub fn press_footer_item(&mut self, pane: &str, id: &str, cx: &mut Context<Self>) -> bool {
        let Some(leaf) = self.spaces.iter().flat_map(|s| s.all()).find(|l| l.id == pane) else { return false };
        let (Some(agent), harness) = (leaf.agent.clone(), leaf.harness.clone().unwrap_or_default()) else { return false };
        let items = self.footer_entries(pane, &agent, &harness);
        let Some(press) = find(&items, id).and_then(|i| i.press.clone()) else { return false };
        self.press_item(&agent, &press, Default::default(), cx);
        true
    }

    fn press_item(&mut self, scope: &str, press: &ItemPress, keys: crate::chat_links::Held, cx: &mut Context<Self>) {
        let zone = if scope == "row" { "strip" } else { "footer" };
        match press {
            ItemPress::Open { url } => {
                self.log(format!("{zone}: opened {url}"));
                // A footer's link opens as one in its agent's pane does; a hidden check app opens nothing.
                let pane = self.spaces.iter().flat_map(|s| s.all()).find(|l| l.agent.as_deref() == Some(scope)).map(|l| l.id.clone());
                match pane {
                    Some(pane) => self.open_page_link(&pane, url, keys, cx),
                    None if !self.hidden => cx.open_url(url),
                    None => {}
                }
            }
            ItemPress::Copy { text } => {
                self.log(format!("{zone}: copied {text}"));
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
            }
            ItemPress::Reveal { path } => {
                let mut record = json!({ "file": path });
                self.open_wheeld_file(super::open_file::FileAt::Path(path.clone()), super::open_file::How::Reveal, &mut record, cx);
                self.log(format!("{zone} reveal: {record}"));
            }
            ItemPress::RefreshUsage => self.refresh_usage(false),
            ItemPress::Action { action, args } => self.run_item_action(scope, action, args),
        }
    }

    /// The bottom row's items at this minute, those past the window's width included: the ones
    /// the plugin pane `strip.artifact` names gave, else the usage strip. None while that pane
    /// has given nothing yet.
    pub(super) fn strip_items(&self) -> Option<Vec<Item>> {
        let space = self.space_id.as_ref();
        if let Some(document) = space.and_then(|s| self.strips.get(s)).and_then(|s| s.items.as_deref()) {
            return Some(parse_items(document));
        }
        let setting = space.and_then(|s| self.strip_artifacts.get(&Some(s.clone()))).or_else(|| self.strip_artifacts.get(&None));
        if setting.is_some_and(|s| !s.is_empty()) {
            return None;
        }
        let mut board = Board::from(&self.settings.usage);
        board.reading |= self.usage_refreshing;
        let machine = self.settings.host.as_ref().map(|h| h.name.clone()).unwrap_or_default();
        Some(usage_strip(&board, now_unix() as i64, &machine))
    }

    /// The built-in strip's logins as the state query gives them, those past the window's width
    /// included, each with the agent and account it is for.
    pub(super) fn usage_strip_json(&self) -> Vec<Value> {
        self.logins(&self.strip_items().unwrap_or_default())
    }

    /// Each item of `items` that is a login of the usage board, or an agent's note that it has none.
    fn logins(&self, items: &[Item]) -> Vec<Value> {
        let board = &self.settings.usage;
        items.iter().filter_map(|item| {
            let (agent, account) = board.agents.iter().find_map(|a| {
                if item.id == format!("note-{}", a.id) {
                    return Some((a.id.clone(), Value::Null));
                }
                a.accounts.iter().find(|c| item.id == format!("{}-{}", a.id, c.id)).map(|c| (a.id.clone(), json!(c.name)))
            })?;
            let mut login = login_json(item);
            (login["agent"], login["account"]) = (json!(agent), account);
            Some(login)
        }).collect()
    }

    /// The strip, `width` wide: the items that fit, then `+N` for the rest.
    pub(super) fn usage_strip_row(&mut self, items: Vec<Item>, width: f32, height: f32, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let place = Place { scope: "row", size: STRIP_SIZE, text: TEXT, gap: LINE_GAP };
        let shown = fitting(&items, place, width - 6. - LINE_GAP, LINE_GAP, MORE_W, window);
        let mut row = div().relative().w(px(width)).h(px(height)).flex().items_center().gap(px(LINE_GAP)).overflow_hidden().whitespace_nowrap().text_size(px(STRIP_SIZE)).text_color(rgb(TEXT)).px(px(3.));
        for item in &shown {
            row = row.child(self.draw_item(item, place, "strip", window, cx));
        }
        // `+N` counts logins, not the dividers between them.
        let logins = |all: &[Item]| all.iter().filter(|i| i.body != ItemBody::Divider).count();
        let more = logins(&items) - logins(&shown);
        if more > 0 {
            row = row.child(div().flex_none().text_color(rgb(DIM)).child(format!("+{more}")));
        }
        self.strip_drawn = Some(json!({ "items": shown.iter().map(item_json).collect::<Vec<_>>(), "entries": self.logins(&shown), "more": more }));
        row
    }
}

/// What a login's item says: its name over its plan, why it has no reading, and a line per window.
fn login_json(item: &Item) -> Value {
    fn words(item: &Item) -> Option<&str> {
        match &item.body {
            ItemBody::Text { text, .. } => Some(text),
            _ => None,
        }
    }
    let parts: &[Item] = match &item.body {
        ItemBody::Row { items, .. } => items,
        _ => &[],
    };
    let mut login = json!({ "top": words(item), "bottom": null, "warn": null, "lines": [] });
    for part in parts {
        match &part.body {
            ItemBody::Column { items, .. } => {
                login["top"] = json!(items.first().and_then(words));
                login["bottom"] = json!(items.get(1).and_then(words));
            }
            ItemBody::Text { text, .. } => login["warn"] = json!(text),
            ItemBody::Grid { rows, .. } => {
                login["lines"] = rows.iter().map(|cells| {
                    let cell = |i: usize| cells.get(i).and_then(words);
                    let tick = cells.get(1).is_some_and(|c| matches!(c.body, ItemBody::Bar { tick: Some(_), .. }));
                    json!({ "label": cell(0), "pct": cell(2), "pace": cell(3), "countdown": cell(4), "tick": tick })
                }).collect();
            }
            _ => {}
        }
    }
    login
}

/// A meter: the drawing sits inside a faint backing, scaled to leave 5 pt at each end.
fn meter_bar(fill: f32, color: u32, tick: Option<f32>) -> gpui::Div {
    let k = (BAR_W - 10.) / BAR_W;
    let top = 3. - BAR_H * k / 2.;
    let fill = (fill.clamp(0., 1.) * BAR_W).max(BAR_H) * k;
    let drawn = |w: f32, color: u32| div().absolute().left(px(4.)).top(px(top)).w(px(w)).h(px(BAR_H * k)).rounded(px(2. * k)).bg(rgb(color));
    let mut bar = div().relative().flex_none().w(px(BAR_W)).h(px(BAR_H + 4.)).rounded(px(4.))
        .bg(rgba(crate::racks::BAR_BACKING_RGBA)).border_1().border_color(rgb(crate::racks::BAR_BACKING_BORDER))
        .child(drawn(BAR_W * k, TRACK))
        .child(drawn(fill, color));
    if let Some(tick) = tick {
        bar = bar.child(div().absolute().left(px(4. + tick * (BAR_W - 1.) * k)).top(px(3. - (BAR_H + 4.) * k / 2.)).w(px(k)).h(px((BAR_H + 4.) * k)).bg(rgb(crate::racks::ON_ACCENT)));
    }
    bar
}

#[cfg(test)]
mod tests {
    use super::fitting_at;

    #[test]
    fn a_kept_item_is_never_dropped_and_the_others_drop_from_the_end() {
        assert_eq!(fitting_at(&[(300., false), (20., true)], 100., 5., 10.), [1]);
        assert_eq!(fitting_at(&[(40., false), (40., false), (40., false)], 100., 5., 10.), [0, 1]);
        assert_eq!(fitting_at(&[(40., false), (55., false)], 100., 5., 10.), [0, 1]);
    }
}
