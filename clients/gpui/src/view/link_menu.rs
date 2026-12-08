//! The link menu (`crate::link_menu`): a right-click or a control-click on a file or page link in
//! a reply, or on an edit tool row, opens it in place of the message menu. Its Copy ▸ and Open in ▸
//! rows open a submenu beside it, on a hover or a press. A hidden check app opens nothing for real:
//! it records what Open in, Default app and Show in Finder would have done (`skipped`).
use super::*;
use crate::appkit::workspace::{self, App};
use super::open_file::{FileAt, How};
use crate::chat_links::Target;
use crate::link_menu::{CopyItem, LinkItem};
use serde_json::{Value, json};

const MENU_W: f32 = super::messages::MENU_W;
const SUB_W: f32 = 200.0;
const ROW_H: f32 = 22.0;
const SEPARATOR_H: f32 = 7.0;
/// The padding above the first row and the border.
const TOP: f32 = 5.0;

/// What the menu is for: a file by its absolute path, or a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Linked {
    File(String),
    Web(String),
}

/// The open link menu.
#[derive(Clone, Debug)]
pub struct LinkMenu {
    pub agent: String,
    pub linked: Linked,
    /// The space's folder, which Copy ▸ Relative path starts from.
    pub folder: String,
    /// The code editors macOS offers for the file, read when the menu opened.
    pub editors: Vec<App>,
    /// The file is on another machine's wheeld.
    pub remote: bool,
    pub x: f32,
    pub y: f32,
    /// The submenu shown beside it: Copy or Open in.
    pub sub: Option<LinkItem>,
}

/// One row of a submenu.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SubRow {
    Copy(CopyItem),
    App(App),
    Default,
}

impl LinkMenu {
    fn web(&self) -> bool {
        matches!(self.linked, Linked::Web(_))
    }
    fn items(&self) -> &'static [LinkItem] {
        LinkItem::all(self.web(), self.remote)
    }
    fn height(&self) -> f32 {
        let items = self.items();
        items.len() as f32 * ROW_H + items.iter().filter(|i| i.separated_above()).count() as f32 * SEPARATOR_H + 8. + 2.
    }
    /// The rows of submenu `item`, with a separator before the default app when editors precede it.
    fn sub_rows(&self, item: LinkItem) -> Vec<SubRow> {
        match item {
            LinkItem::Copy => CopyItem::ALL.into_iter().map(SubRow::Copy).collect(),
            LinkItem::OpenIn => self.editors.iter().cloned().map(SubRow::App).chain([SubRow::Default]).collect(),
            _ => vec![],
        }
    }
    fn sub_height(&self, item: LinkItem) -> f32 {
        let rows = self.sub_rows(item);
        let separator = if rows.len() > 1 && item == LinkItem::OpenIn { SEPARATOR_H } else { 0. };
        rows.len() as f32 * ROW_H + separator + 8. + 2.
    }
    /// Where submenu `item` is drawn, beside its row and inside `viewport`.
    fn sub_rect(&self, item: LinkItem, viewport: (f32, f32)) -> Rect {
        let mut top = self.y + TOP;
        for i in self.items() {
            if i.separated_above() {
                top += SEPARATOR_H;
            }
            if *i == item {
                break;
            }
            top += ROW_H;
        }
        let h = self.sub_height(item);
        let right = self.x + MENU_W - 4.;
        let x = if right + SUB_W > viewport.0 - 4. { (self.x - SUB_W + 4.).max(0.) } else { right };
        Rect { x, y: (top - TOP).min(viewport.1 - h - 4.).max(0.), w: SUB_W, h }
    }
    /// The rect that holds the menu and its open submenu.
    pub fn bounds(&self, viewport: (f32, f32)) -> Rect {
        let main = Rect { x: self.x, y: self.y, w: MENU_W, h: self.height() };
        let Some(sub) = self.sub.map(|s| self.sub_rect(s, viewport)) else { return main };
        let (x, y) = (main.x.min(sub.x), main.y.min(sub.y));
        Rect { x, y, w: (main.x + main.w).max(sub.x + sub.w) - x, h: (main.y + main.h).max(sub.y + sub.h) - y }
    }
}

impl SubRow {
    fn id(&self) -> String {
        match self {
            SubRow::Copy(c) => c.id().to_owned(),
            SubRow::App(app) => format!("open-app:{}", app.bundle),
            SubRow::Default => "open-default".to_owned(),
        }
    }
    fn title(&self, web: bool) -> String {
        match self {
            SubRow::Copy(c) => c.title().to_owned(),
            SubRow::App(app) => app.name.clone(),
            SubRow::Default if web => "Default browser".to_owned(),
            SubRow::Default => "Default app".to_owned(),
        }
    }
}

impl Client {
    /// Open the link menu for `address` in `agent`'s chat at the press. False, and nothing opens,
    /// when the address is neither a file nor a page.
    pub fn open_link_menu(&mut self, agent: &str, address: &str, x: f32, y: f32) -> bool {
        let dir = self.agent_place(agent).map(|p| p.2).unwrap_or_default();
        let linked = match Target::from_address(address) {
            Some(Target::Web(url)) => Linked::Web(url),
            Some(Target::File { path, .. }) => Linked::File(self.on_host(&path, &dir)),
            _ => return false,
        };
        self.open_linked(agent, linked, x, y)
    }
    /// Open the link menu for the file an edit tool row changed, `path` as the row names it.
    pub fn open_edit_menu(&mut self, agent: &str, path: &str, x: f32, y: f32) -> bool {
        let dir = self.agent_place(agent).map(|p| p.2).unwrap_or_default();
        self.open_linked(agent, Linked::File(self.on_host(path, &dir)), x, y)
    }
    /// `path` made absolute against `dir` on wheeld's machine: a `~/` path on another machine
    /// keeps its `~`, which that wheeld reads as its own home.
    fn on_host(&self, path: &str, dir: &str) -> String {
        if self.daemon_is_remote() && (path == "~" || path.starts_with("~/")) {
            return path.to_owned();
        }
        crate::link_menu::absolute(path, dir)
    }
    fn open_linked(&mut self, agent: &str, linked: Linked, x: f32, y: f32) -> bool {
        let place = self.agent_place(agent);
        let folder = place.as_ref().and_then(|p| self.spaces.iter().find(|s| s.id == p.0)).map(|s| s.cwd.clone()).unwrap_or_default();
        let editors = match &linked {
            Linked::File(path) => workspace::editors_for(path),
            Linked::Web(_) => vec![],
        };
        self.close_space_menu();
        self.close_pane_menu();
        self.close_title_menu();
        self.message_menu = None;
        let remote = self.daemon_is_remote();
        let mut menu = LinkMenu { agent: agent.to_owned(), linked, folder, editors, remote, x: 0., y: 0., sub: None };
        menu.x = x.min(self.win.viewport.0 - MENU_W - 4.).max(0.);
        menu.y = y.min(self.win.viewport.1 - menu.height() - 4.).max(0.);
        self.log(format!("transcript {agent}: link menu: {}", self.link_menu_lines(&menu).join(" | ")));
        self.link_menu = Some(menu);
        self.sync_sidebar_overlay();
        true
    }
    pub fn close_link_menu(&mut self) {
        if self.link_menu.take().is_some() {
            self.sync_sidebar_overlay();
        }
    }
    fn link_menu_lines(&self, menu: &LinkMenu) -> Vec<String> {
        menu.items().iter().flat_map(|i| i.separated_above().then(|| "-".to_owned()).into_iter().chain([if i.submenu() { format!("{} ▸", i.title()) } else { i.title().to_owned() }])).collect()
    }
    /// Show submenu `sub` (none closes it).
    fn show_link_sub(&mut self, sub: Option<LinkItem>) {
        if let Some(menu) = self.link_menu.as_mut()
            && menu.sub != sub
        {
            menu.sub = sub;
            self.sync_sidebar_overlay();
        }
    }
    /// Run the link menu's item `id` (a first-level row or a submenu row). False when no menu is
    /// open or it has no such item.
    pub fn run_link_action(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.link_menu.clone() else { return false };
        if let Some(item) = menu.items().iter().find(|i| i.id() == id).copied() {
            if item.submenu() {
                self.show_link_sub(Some(item));
                return true;
            }
        } else if !menu.items().iter().filter(|i| i.submenu()).any(|i| menu.sub_rows(*i).iter().any(|r| r.id() == id)) {
            return false;
        }
        self.close_link_menu();
        let agent = menu.agent.as_str();
        let (path, address) = match &menu.linked {
            Linked::File(p) => (Some(p.as_str()), p.clone()),
            Linked::Web(u) => (None, u.clone()),
        };
        self.press(format!("link menu {agent} {id}"));
        let mut record = json!({"agent": agent, "action": id, "link": address});
        let hidden = self.hidden;
        let copy = |record: &mut Value, text: String, cx: &mut Context<Self>| {
            record["copied"] = json!(text);
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        };
        match id {
            "attach" => {
                self.attach_quote(agent, &address);
                record["attached"] = json!(true);
            }
            "copy-link" => copy(&mut record, address.clone(), cx),
            "reveal" => {
                if let Some(p) = path {
                    self.open_wheeld_file(FileAt::Path(p.to_owned()), How::Reveal, &mut record, cx);
                }
            }
            "open-default" => match path {
                Some(p) => self.open_wheeld_file(FileAt::Path(p.to_owned()), How::Default, &mut record, cx),
                None => {
                    record["url"] = json!(address);
                    record["skipped"] = json!(hidden);
                    if !hidden {
                        cx.open_url(&address);
                    }
                }
            },
            other => {
                if let Some(c) = CopyItem::ALL.into_iter().find(|c| c.id() == other) {
                    copy(&mut record, c.text(&address, &menu.folder), cx);
                } else if let Some(app) = other.strip_prefix("open-app:").and_then(|b| menu.editors.iter().find(|a| a.bundle == b)) {
                    record["app"] = json!({"name": app.name, "bundle": app.bundle, "path": app.path});
                    self.open_wheeld_file(FileAt::Path(address.clone()), How::App(app.path.clone()), &mut record, cx);
                }
            }
        }
        self.log(format!("transcript {agent}: link menu {record}"));
        self.links.menu_last = Some(record);
        true
    }
    /// One row of the menu or a submenu: its title, a `›` when it opens a submenu, a hover that
    /// shows its submenu (or closes another), and a press that runs it.
    fn link_row(&self, agent: &str, id: String, title: String, opens: Option<Option<LinkItem>>, cx: &mut Context<Self>) -> impl IntoElement {
        let run = id.clone();
        let mut row = div().id(gpui::SharedString::from(format!("link-menu-{id}"))).relative().h(px(ROW_H)).px(px(10.)).flex().items_center().justify_between().whitespace_nowrap().overflow_hidden()
            .text_color(rgb(crate::racks::TEXT_PRIMARY)).cursor_pointer().hover(|s| s.bg(rgb(crate::racks::SURFACE_SELECTED))).child(title)
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.run_link_action(&run, cx);
                cx.notify();
            }))
            .child(recorded(agent, &format!("link-menu:{id}"), &self.controls));
        if let Some(sub) = opens {
            if sub.is_some() {
                row = row.child(div().text_color(rgb(crate::racks::TEXT_SECONDARY)).child("›"));
            }
            row = row.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.show_link_sub(sub);
                    cx.notify();
                }
            }));
        }
        row
    }
    fn menu_list(x: f32, y: f32, w: f32) -> gpui::Div {
        // It occludes the rows under it, so a right press on the menu never opens another.
        div().occlude().absolute().left(px(x)).top(px(y)).w(px(w)).py(px(4.)).rounded_md().bg(rgb(crate::racks::SURFACE_CONTROL)).border_1().border_color(rgb(crate::racks::LINE_DIVIDER)).flex().flex_col().text_xs()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }
    fn menu_separator() -> gpui::Div {
        div().h(px(1.)).my(px(3.)).bg(rgb(crate::racks::LINE_DIVIDER))
    }
    /// The open menu and its submenu, anchored at the press that opened it.
    pub fn link_menu_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let menu = self.link_menu.clone()?;
        let mut list = Self::menu_list(menu.x, menu.y, MENU_W);
        for item in menu.items() {
            if item.separated_above() {
                list = list.child(Self::menu_separator());
            }
            let opens = if item.submenu() { Some(*item) } else { None };
            list = list.child(self.link_row(&menu.agent, item.id().to_owned(), item.title().to_owned(), Some(opens), cx));
        }
        let mut out = div().absolute().top_0().left_0().size_full().child(list);
        if let Some(sub) = menu.sub {
            let r = menu.sub_rect(sub, self.win.viewport);
            let mut list = Self::menu_list(r.x, r.y, r.w);
            for row in menu.sub_rows(sub) {
                if row == SubRow::Default && sub == LinkItem::OpenIn && !menu.editors.is_empty() {
                    list = list.child(Self::menu_separator());
                }
                list = list.child(self.link_row(&menu.agent, row.id(), row.title(menu.web()), None, cx));
            }
            out = out.child(list);
        }
        Some(out)
    }
    /// The link menu for `/state`: what is open, its rows and submenus as drawn, and what its last
    /// item did.
    pub fn link_menu_json(&self) -> Value {
        let open = self.link_menu.as_ref().map(|m| {
            let subs: serde_json::Map<String, Value> = m.items().iter().filter(|i| i.submenu()).map(|i| {
                let rows = m.sub_rows(*i);
                let lines: Vec<String> = rows.iter().flat_map(|r| (*r == SubRow::Default && *i == LinkItem::OpenIn && rows.len() > 1).then(|| "-".to_owned()).into_iter().chain([r.title(m.web())])).collect();
                (i.id().to_owned(), json!(lines))
            }).collect();
            let r = m.bounds(self.win.viewport);
            json!({"agent": m.agent, "kind": if m.web() { "web" } else { "file" }, "remote": m.remote, "link": match &m.linked { Linked::File(p) | Linked::Web(p) => p }, "folder": m.folder,
                "frame": [m.x, m.y, MENU_W, m.height()], "bounds": [r.x, r.y, r.w, r.h], "sub": m.sub.map(|s| s.id()), "items": self.link_menu_lines(m), "submenus": subs,
                "editors": m.editors.iter().map(|a| json!({"name": a.name, "bundle": a.bundle})).collect::<Vec<_>>()})
        });
        json!({"open": open, "last": self.links.menu_last})
    }
}

/// An edit tool row's right-click and control-click open the link menu for its file.
pub(super) fn edit_presses(el: gpui::Div, agent: &str, path: &str, cx: &mut Context<Client>) -> gpui::Div {
    let (a, b, p, q) = (agent.to_owned(), agent.to_owned(), path.to_owned(), path.to_owned());
    el.on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
        if this.open_edit_menu(&a, &p, f32::from(e.position.x), f32::from(e.position.y)) {
            cx.stop_propagation();
            cx.notify();
        }
    }))
    .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
        if e.modifiers.control && this.open_edit_menu(&b, &q, f32::from(e.position.x), f32::from(e.position.y)) {
            cx.stop_propagation();
            cx.notify();
        }
    }))
}
