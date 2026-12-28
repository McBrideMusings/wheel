//! The session switcher the title row's host pill opens (D3, ADR-0057), laid out as Rex's: a
//! filter field, a section per host the app knows with a new-session button and its sessions,
//! then New Session and Add Remote Host…. The rows and their places are `crate::switcher`; this
//! draws them, takes the keys and runs the row chosen.
use gpui::rems;
use super::fields::FieldId;
use super::title::TitleMenu;
use super::*;
use crate::racks;
use crate::switcher::{self as rows_of, Entry, Host, Input, Kind, Row};
use serde_json::{Value, json};

/// The switcher's own state while it is open.
#[derive(Clone, Debug, Default)]
pub struct State {
    pub filter: String,
    /// The id of the row the keyboard is on.
    pub selected: Option<String>,
}

/// The filter field's placeholder.
pub const PLACEHOLDER: &str = "Filter or create…";

impl Client {
    pub fn open_switcher(&mut self) {
        self.switcher = State::default();
        self.toggle_title_menu(TitleMenu::Switcher);
        self.switcher.selected = rows_of::first(&self.switcher_rows());
    }
    pub fn switcher_open(&self) -> bool {
        self.title_menu == Some(TitleMenu::Switcher)
    }
    /// The hosts as the rows list them: each connected server with its sessions, this window's
    /// session checked and each of its sessions carrying its agents' most urgent mark (the other
    /// hosts' spaces are not held here, so their sessions carry none).
    fn switcher_hosts(&self) -> Vec<Host> {
        let here = self.server();
        let up = self.link == Link::Up;
        let entries = self.sessions.iter().map(|s| Entry {
            id: s.id.clone(), name: s.name.clone(),
            sound: self.spaces.iter().filter(|sp| s.spaces.contains(&sp.id)).any(|sp| self.space_sounds(sp)),
            status: crate::status::most_urgent(self.spaces.iter().filter(|sp| s.spaces.contains(&sp.id)), &self.status_dots),
        }).collect::<Vec<_>>();
        let own = |name: String, icon: &str, color: Option<String>| Host {
            key: here.to_owned(), name, icon: icon.to_owned(), color, up, current: true, sessions: entries.clone(), shown: self.session_id.clone(),
        };
        let other = |g: &crate::directory::Group| Host {
            key: g.key.clone(), name: g.name.clone(), icon: g.icon().into(), color: g.color.clone(), up: g.up, current: false,
            sessions: g.sessions.iter().map(|(id, name)| Entry { id: id.clone(), name: name.clone(), status: None, sound: g.tabs.iter().filter(|(s, _)| s == id).flat_map(|(_, tabs)| tabs).any(|t| t.sounds(&g.key)) }).collect(), shown: None,
        };
        let groups = crate::directory::groups();
        if !groups.iter().any(|g| g.key == here) {
            return std::iter::once(own("This Mac".into(), "laptopcomputer", None)).chain(groups.iter().map(other)).collect();
        }
        // This Mac's own wheeld reads "This Mac", as the session pill names it.
        let name = |g: &crate::directory::Group| if g.key == "local" { "This Mac".to_owned() } else { g.name.clone() };
        groups.iter().map(|g| if g.key == here { own(name(g), g.icon(), g.color.clone()) } else { other(g) }).collect()
    }
    /// The rows now, the filter applied.
    pub fn switcher_rows(&self) -> Vec<Row> {
        let hosts = self.switcher_hosts();
        let input = Input {
            hosts: &hosts,
            new_session_keys: self.keymap.symbol("new-session"),
            can_create: self.link == Link::Up,
        };
        rows_of::rows(&input, &self.switcher.filter)
    }
    /// The card and each row's place under the host pill.
    pub fn switcher_placed(&self) -> Option<(Vec<Row>, rows_of::Placed)> {
        if !self.switcher_open() {
            return None;
        }
        let anchor = self.header_chips().into_iter().find(|c| c.hit == Hit::Host)?.rect;
        let rows = self.switcher_rows();
        let placed = rows_of::place(&rows, anchor, self.win.viewport);
        Some((rows, placed))
    }

    /// The filter field's text changed: the rows narrow and the keyboard goes to the first.
    pub fn switcher_typed(&mut self, text: &str) {
        if !self.switcher_open() {
            return;
        }
        self.switcher.filter = text.replace(['\n', '\r'], " ");
        let rows = self.switcher_rows();
        self.switcher.selected = if self.switcher.filter.is_empty() { rows_of::first(&rows) } else { rows.iter().find(|r| r.selectable()).map(|r| r.id.clone()) };
    }
    /// A key while the switcher is open: arrows move, Return chooses, Esc closes.
    /// Text, and chords the keymap owns, are not its.
    pub fn switcher_key(&mut self, key: &str) -> bool {
        match key {
            "escape" if self.space_menu.is_some() => self.close_space_menu(),
            "escape" => self.close_title_menu(),
            "up" | "down" | "tab" => {
                let rows = self.switcher_rows();
                self.switcher.selected = rows_of::step(&rows, self.switcher.selected.as_deref(), if key == "up" { -1 } else { 1 });
            }
            "enter" => {
                if let Some(id) = self.switcher.selected.clone() {
                    self.run_switcher(&id);
                }
            }
            _ => return false,
        }
        true
    }

    /// Choose a row, or a heading's new-session button (`new-session:<host>`).
    pub fn run_switcher(&mut self, id: &str) {
        let rows = self.switcher_rows();
        let button = rows.iter().find_map(|r| r.button.as_ref().filter(|(b, _)| b == id).map(|(_, on)| *on));
        let row = rows.iter().find(|r| r.id == id);
        let enabled = match (row, button) {
            (Some(r), _) => r.enabled,
            (None, Some(on)) => on,
            (None, None) => {
                self.log(format!("switcher: no row {id}"));
                return;
            }
        };
        if !enabled {
            self.log(format!("switcher: {id} not available"));
            return;
        }
        self.log(format!("switcher: {id}"));
        let create = row.filter(|r| r.kind == Kind::Create).map(|_| self.switcher.filter.trim().to_owned());
        self.close_title_menu();
        if let Some(rest) = id.strip_prefix("session:") {
            match rest.split_once(':') {
                Some((server, session)) if server != self.server() => crate::directory::ask(crate::directory::Ask::Switch { window: self.window_id.clone(), server: server.to_owned(), session: session.to_owned() }),
                Some((_, session)) => self.select_session(session),
                None => self.select_session(rest),
            }
        } else if id == "new-session" {
            self.new_session_named(None);
        } else if let Some(server) = id.strip_prefix("new-session:") {
            if server == self.server() {
                self.new_session_named(None);
            } else {
                crate::directory::ask(crate::directory::Ask::NewSession { window: self.window_id.clone(), server: server.to_owned() });
            }
        } else if id == "add-server" {
            self.begin_add_server();
        } else if let Some(name) = create {
            self.new_session_named(Some(name));
        }
    }

    /// Make a session on this window's host and show it once listed, named `name` or at random.
    pub fn new_session_named(&mut self, name: Option<String>) {
        let name = name.unwrap_or_else(|| {
            let taken: Vec<&str> = self.sessions.iter().map(|s| s.name.as_str()).collect();
            header::session_name(&taken)
        });
        let req = self.req();
        self.layout_reqs.insert(req);
        self.session_show_req = Some(req);
        let dir = Some(self.new_session_dir());
        self.send(&ClientMsg::SessionNew { req: Some(req), name, dir });
    }

    /// The open switcher for `/state`: the field, the rows with their frames, the card.
    pub fn switcher_json(&self) -> Value {
        let Some((rows, placed)) = self.switcher_placed() else { return Value::Null };
        let frame = |r: crate::layout::Rect| json!([r.x, r.y, r.w, r.h]);
        json!({
            "kind": "switcher",
            "filter": self.switcher.filter,
            "placeholder": PLACEHOLDER,
            "selected": self.switcher.selected,
            "card": frame(placed.card),
            "field": frame(placed.field),
            "list": frame(placed.list),
            "content": placed.content,
            "rows": rows.iter().zip(&placed.rows).map(|(r, rect)| json!({
                "id": r.id, "title": r.title, "keys": r.trailing, "checked": r.checked, "enabled": r.enabled,
                "heading": r.kind == Kind::Heading, "selected": self.switcher.selected.as_deref() == Some(r.id.as_str()), "sound": r.sound,
                "status": r.status.as_ref().map(crate::status::rank),
                "button": r.button.as_ref().map(|(id, on)| json!({"id": id, "enabled": on, "frame": frame(rows_of::button_rect(*rect))})),
                "frame": frame(*rect),
            })).collect::<Vec<_>>(),
        })
    }

    /// The card: the field, then the rows in a list that scrolls when the window is short.
    pub(super) fn switcher_element(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (rows, placed) = self.switcher_placed()?;
        let card = placed.card;
        let rel = |r: crate::layout::Rect| (r.x - card.x, r.y - card.y);
        let mut el = div().absolute().left(px(card.x)).top(px(card.y)).w(px(card.w)).h(px(card.h)).rounded(px(racks::desktop::MENU_RADIUS)).bg(rgba(racks::MENU_BG_RGBA))
            .border_1().border_color(rgb(racks::MENU_BORDER)).shadow_lg().overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()));
        el = el.child(super::holes::hole(racks::desktop::MENU_RADIUS));
        let (fx, fy) = rel(placed.field);
        el = el.child(div().absolute().left(px(fx)).top(px(fy)).w(px(placed.field.w)).h(px(placed.field.h)).rounded(px(8.)).bg(rgb(racks::SURFACE_RAISED)).px(px(8.)).flex().items_center().gap(px(6.))
            .text_size(rems(13. / 16.)).text_color(rgb(racks::TEXT_PRIMARY))
            .children(self.symbol("magnifyingglass", 12., racks::TEXT_SECONDARY))
            .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().child(self.field_element(&FieldId::SwitcherFilter, &self.switcher.filter))));
        let (lx, ly) = rel(placed.list);
        let mut list = div().relative().w(px(placed.list.w)).h(px(placed.content));
        for ((row, rect), divider) in rows.iter().zip(&placed.rows).zip(&placed.dividers) {
            if let Some(d) = divider {
                list = list.child(div().absolute().left(px(d.x - placed.list.x)).top(px(d.y - placed.list.y)).w(px(d.w)).h(px(d.h)).bg(rgb(racks::LINE_DIVIDER)));
            }
            list = list.child(self.switcher_row(row, *rect, placed.list, cx));
        }
        el = el.child(div().id("switcher-rows").absolute().left(px(lx)).top(px(ly)).w(px(placed.list.w)).h(px(placed.list.h)).overflow_y_scroll().child(list));
        Some(el)
    }

    fn switcher_row(&self, row: &Row, rect: crate::layout::Rect, list: crate::layout::Rect, cx: &mut Context<Self>) -> gpui::AnyElement {
        let at = |d: gpui::Div| d.absolute().left(px(rect.x - list.x)).top(px(rect.y - list.y)).w(px(rect.w)).h(px(rect.h));
        if row.kind == Kind::Heading {
            let colour = super::title::tint(row.color.as_deref()).unwrap_or(racks::TEXT_SECONDARY);
            let mut head = at(div()).pl(px(6.)).pr(px(2.)).flex().items_center().gap(px(6.)).text_size(rems(13. / 16.)).text_color(rgb(racks::TEXT_SECONDARY))
                .child(div().w(px(18.)).flex_none().flex().justify_center().children(self.symbol(&row.icon, 13., colour)))
                .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(row.title.clone()));
            if let Some((button, on)) = row.button.clone() {
                let tone = if on { racks::TEXT_SECONDARY } else { racks::TEXT_TERTIARY };
                let b = div().id(gpui::SharedString::from(button.clone())).w(px(rows_of::BUTTON)).h(px(rows_of::BUTTON)).flex_none().rounded(px(6.)).flex().items_center().justify_center()
                    .children(self.symbol("plus.rectangle.on.rectangle", 13., tone));
                head = head.child(if on {
                    let tip = format!("New Session on {}", row.title);
                    b.cursor_pointer().hover(|s| s.bg(rgba(racks::HOVER_RGBA))).active(|s| s.bg(rgb(racks::MENU_SELECTED))).tooltip(crate::tooltip::tip(&tip))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                            this.run_switcher(&button);
                            cx.stop_propagation();
                            cx.notify();
                        }))
                        .into_any_element()
                } else {
                    b.into_any_element()
                });
            }
            let Some(host) = row.id.strip_prefix("host:").map(str::to_owned) else { return head.into_any_element() };
            return head
                .id(gpui::SharedString::from(row.id.clone()))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_space_menu(&format!("host:{host}"), f32::from(e.position.x), f32::from(e.position.y));
                    cx.notify();
                }))
                .into_any_element();
        }
        let selected = self.switcher.selected.as_deref() == Some(row.id.as_str());
        let id = row.id.clone();
        let text = if row.enabled { racks::TEXT_PRIMARY } else { racks::TEXT_TERTIARY };
        let lead = match row.kind {
            Kind::Session => div().w(px(18.)).flex_none().flex().justify_center().text_size(rems(12. / 16.)).child(if row.checked { "✓" } else { "" }).into_any_element(),
            _ => div().w(px(18.)).flex_none().flex().justify_center().children(self.symbol(&row.icon, 13., racks::TEXT_CODE)).into_any_element(),
        };
        // The name and its mark sit together, as Rex's blue dot follows the session's name.
        let name = div().flex_1().min_w(px(0.)).flex().items_center().gap(px(6.))
            .children(self.speaker(row.sound, 13.))
            .child(div().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(row.title.clone()))
            .children(row.status.as_ref().and_then(|s| crate::status::dot(s, &self.status_dots, gpui::ElementId::Name(format!("switcher-dot-{}", row.id).into()))));
        let el = at(div()).px(px(6.)).rounded(px(7.)).flex().items_center().gap(px(6.)).text_size(rems(13. / 16.)).font_weight(gpui::FontWeight::MEDIUM).text_color(rgb(text))
            .when(selected, |d| d.bg(rgb(racks::MENU_SELECTED)))
            .child(lead)
            .child(name)
            .child(div().flex_none().text_size(rems(12. / 16.)).text_color(if selected { rgba(racks::ON_ACCENT_HINT_RGBA) } else { rgb(racks::TEXT_SECONDARY) }).child(row.trailing.clone()));
        if !row.enabled {
            return el.into_any_element();
        }
        let hover = id.clone();
        let session = id.strip_prefix("session:").map(|rest| match rest.split_once(':') {
            Some((host, session)) => format!("session:{host}:{session}"),
            None => format!("session:{}:{rest}", self.server()),
        });
        let el = el.when_some(session, |el, key| el.on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.open_space_menu(&key, f32::from(e.position.x), f32::from(e.position.y));
            cx.notify();
        })));
        el.id(gpui::SharedString::from(id.clone())).cursor_pointer()
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered && this.switcher.selected.as_deref() != Some(hover.as_str()) {
                        this.switcher.selected = Some(hover.clone());
                        cx.notify();
                    }
                }))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    this.run_switcher(&id);
                    cx.stop_propagation();
                    cx.notify();
                }))
            .into_any_element()
    }
}
