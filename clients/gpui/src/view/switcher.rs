//! The host and space switcher the title row's host pill opens (D3, ADR-0057): a filter field,
//! Orchestrator, a section per host the app knows with a new-session button and its spaces or
//! sessions, then New Session, New Session on Host… and Add Remote Host…. The rows and their
//! places are `crate::switcher`; this draws them, takes the keys and runs the row chosen.
use super::fields::FieldId;
use super::title::TitleMenu;
use super::*;
use crate::racks;
use crate::switcher::{self as rows_of, Host, Input, Kind, Row, Stage};
use serde_json::{Value, json};

/// The switcher's own state while it is open.
#[derive(Clone, Debug, Default)]
pub struct State {
    pub filter: String,
    /// The id of the row the keyboard is on.
    pub selected: Option<String>,
    pub stage: Stage,
}

/// The filter field's placeholder.
pub const PLACEHOLDER: &str = "Filter or create…";
/// The placeholder while New Session on Host… lists the hosts.
pub const HOSTS_PLACEHOLDER: &str = "Filter hosts…";

impl Client {
    pub fn open_switcher(&mut self) {
        self.switcher = State::default();
        self.toggle_title_menu(TitleMenu::Switcher);
        self.switcher.selected = rows_of::first(&self.switcher_rows());
    }
    pub fn switcher_open(&self) -> bool {
        self.title_menu == Some(TitleMenu::Switcher)
    }
    pub fn switcher_placeholder(&self) -> &'static str {
        if self.switcher.stage == Stage::Hosts { HOSTS_PLACEHOLDER } else { PLACEHOLDER }
    }

    /// The hosts as the rows list them: each connected server, this window's with the shown
    /// session's spaces and the sessions the window could show instead.
    fn switcher_hosts(&self) -> Vec<Host> {
        let here = self.server();
        let up = self.link == Link::Up;
        let spaces: Vec<(String, String)> = self.session_spaces().iter().map(|s| (s.id.clone(), s.name.clone())).collect();
        let own = |name: String, icon: &str, color: Option<String>| Host {
            key: here.to_owned(), name, icon: icon.to_owned(), color, up, current: true, spaces: spaces.clone(), shown: self.space_id.clone(),
            sessions: self.sessions.iter().filter(|s| Some(&s.id) != self.session_id.as_ref()).map(|s| (s.id.clone(), s.name.clone())).collect(),
        };
        let groups = crate::directory::groups();
        if !groups.iter().any(|g| g.key == here) {
            return std::iter::once(own("This Mac".into(), "desktopcomputer", None))
                .chain(groups.iter().map(|g| Host { key: g.key.clone(), name: g.name.clone(), icon: g.icon().into(), color: g.color.clone(), up: g.up, current: false, spaces: vec![], shown: None, sessions: g.sessions.clone() })).collect();
        }
        groups.iter().map(|g| if g.key == here { own(g.name.clone(), g.icon(), g.color.clone()) } else {
            Host { key: g.key.clone(), name: g.name.clone(), icon: g.icon().into(), color: g.color.clone(), up: g.up, current: false, spaces: vec![], shown: None, sessions: g.sessions.clone() }
        }).collect()
    }
    /// The rows now: the filter and the stage applied.
    pub fn switcher_rows(&self) -> Vec<Row> {
        let hosts = self.switcher_hosts();
        let keys = |i: usize| if i < 8 { self.keymap.symbol(&format!("space-{}", i + 1)) } else { self.keymap.symbol("last-space") };
        let input = Input {
            hosts: &hosts,
            orchestrator: self.mode_offered("orchestrator"),
            orchestrator_keys: self.keymap.symbol("mode-orchestrator"),
            new_session_keys: self.keymap.symbol("new-session"),
            can_create: self.link == Link::Up,
            space_keys: &keys,
        };
        rows_of::rows(&input, self.switcher.stage, &self.switcher.filter)
    }
    /// The card and each row's place under the host pill.
    pub fn switcher_placed(&self) -> Option<(Vec<Row>, rows_of::Placed)> {
        if !self.switcher_open() {
            return None;
        }
        let anchor = self.header_chips().into_iter().find(|c| c.hit == Hit::Host)?.rect;
        let rows = self.switcher_rows();
        let placed = rows_of::place(&rows, anchor, self.viewport);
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
    /// A key while the switcher is open: arrows move, Return chooses, Esc goes back a stage or closes.
    /// Text, and chords the keymap owns, are not its.
    pub fn switcher_key(&mut self, key: &str) -> bool {
        match key {
            "escape" => {
                if self.switcher.stage == Stage::Hosts {
                    self.switcher.stage = Stage::Root;
                    self.switcher.filter.clear();
                    self.switcher.selected = rows_of::first(&self.switcher_rows());
                } else {
                    self.close_title_menu();
                }
            }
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
        if id == "new-session-on-host" {
            self.switcher.stage = Stage::Hosts;
            self.switcher.filter.clear();
            self.switcher.selected = rows_of::first(&self.switcher_rows());
            return;
        }
        let create = row.filter(|r| r.kind == Kind::Create).map(|_| self.switcher.filter.trim().to_owned());
        self.close_title_menu();
        if id == "orchestrator" {
            self.set_mode("orchestrator");
        } else if let Some(space) = id.strip_prefix("space:") {
            self.select_space(space);
        } else if let Some(rest) = id.strip_prefix("session:") {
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
        self.send(&ClientMsg::SessionNew { req: Some(req), name });
    }

    /// The open switcher for `/state`: the field, the rows with their frames, the card.
    pub fn switcher_json(&self) -> Value {
        let Some((rows, placed)) = self.switcher_placed() else { return Value::Null };
        let frame = |r: crate::layout::Rect| json!([r.x, r.y, r.w, r.h]);
        json!({
            "kind": "switcher",
            "filter": self.switcher.filter,
            "placeholder": self.switcher_placeholder(),
            "stage": format!("{:?}", self.switcher.stage).to_lowercase(),
            "selected": self.switcher.selected,
            "card": frame(placed.card),
            "field": frame(placed.field),
            "list": frame(placed.list),
            "content": placed.content,
            "rows": rows.iter().zip(&placed.rows).map(|(r, rect)| json!({
                "id": r.id, "title": r.title, "keys": r.trailing, "checked": r.checked, "enabled": r.enabled,
                "heading": r.kind == Kind::Heading, "selected": self.switcher.selected.as_deref() == Some(r.id.as_str()),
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
        let (fx, fy) = rel(placed.field);
        el = el.child(div().absolute().left(px(fx)).top(px(fy)).w(px(placed.field.w)).h(px(placed.field.h)).rounded(px(12.)).bg(rgb(racks::SURFACE_RAISED)).px(px(12.)).flex().items_center().gap(px(8.))
            .text_size(px(14.)).text_color(rgb(racks::TEXT_PRIMARY))
            .children(self.symbol("magnifyingglass", 14., racks::TEXT_SECONDARY))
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
            let mut head = at(div()).pl(px(10.)).pr(px(6.)).flex().items_center().gap(px(8.)).text_size(px(13.)).text_color(rgb(racks::TEXT_SECONDARY))
                .child(div().w(px(22.)).flex_none().flex().justify_center().children(self.symbol(&row.icon, 14., colour)))
                .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(row.title.clone()));
            if let Some((button, on)) = row.button.clone() {
                let tone = if on { racks::TEXT_SECONDARY } else { racks::TEXT_TERTIARY };
                let mut b = div().w(px(rows_of::BUTTON)).h(px(rows_of::BUTTON)).flex_none().flex().items_center().justify_center().children(self.symbol("plus.rectangle.on.rectangle", 15., tone));
                if on {
                    b = b.cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        this.run_switcher(&button);
                        cx.stop_propagation();
                        cx.notify();
                    }));
                }
                head = head.child(b);
            }
            return head.into_any_element();
        }
        let selected = self.switcher.selected.as_deref() == Some(row.id.as_str());
        let id = row.id.clone();
        let text = if row.enabled { racks::TEXT_PRIMARY } else { racks::TEXT_TERTIARY };
        let lead = match row.kind {
            Kind::Space | Kind::Session => div().w(px(22.)).flex_none().flex().justify_center().text_size(px(13.)).child(if row.checked { "✓" } else { "" }).into_any_element(),
            _ => div().w(px(22.)).flex_none().flex().justify_center().children(self.symbol(&row.icon, 16., racks::TEXT_CODE)).into_any_element(),
        };
        let el = at(div()).px(px(10.)).rounded(px(10.)).flex().items_center().gap(px(8.)).text_size(px(14.)).text_color(rgb(text))
            .when(selected, |d| d.bg(rgb(racks::MENU_SELECTED)))
            .child(lead)
            .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(row.title.clone()))
            .child(div().flex_none().text_size(px(12.5)).text_color(if selected { rgba(racks::ON_ACCENT_HINT_RGBA) } else { rgb(racks::TEXT_SECONDARY) }).child(row.trailing.clone()));
        if !row.enabled {
            return el.into_any_element();
        }
        let hover = id.clone();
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
