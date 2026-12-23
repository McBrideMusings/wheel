//! The link menu (`crate::link_menu`): a right-click or a control-click on a file or page link in
//! a reply, or on an edit tool row, opens it in place of the message menu. Its Copy ▸ and Open in ▸
//! rows open a submenu beside it, on a hover or a press. A hidden check app opens nothing for real:
//! it records what Open in, Default app and Show in Finder would have done (`skipped`).
use super::*;
use crate::appkit::workspace::{self, App};
use super::open_file::{FileAt, How};
use crate::chat_links::Target;
use crate::link_menu::{CopyItem, LinkItem};
use crate::menu::MenuItem;
use serde_json::{Value, json};

const MENU_W: f32 = super::messages::MENU_W;
const SUB_W: f32 = 200.0;
const ROW_H: f32 = 22.0;
const LOOK: super::menu::Look = super::menu::Look { w: MENU_W, sub_w: SUB_W, row_h: ROW_H };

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
    /// The rows as drawn: Copy ▸ and Open in ▸ hold their submenus, and a divider comes before Open in
    /// and, in Open in, before the default app when editors precede it.
    fn entries(&self) -> Vec<MenuItem> {
        self.items().iter().map(|i| {
            let row = MenuItem::new(i.id(), i.title(), u8::from(i.separated_above() || *i == LinkItem::Reveal));
            let subs = self.sub_rows(*i).into_iter().map(|r| MenuItem::new(r.id(), r.title(self.web()), u8::from(r == SubRow::Default && !self.editors.is_empty()))).collect();
            row.submenu(subs)
        }).collect()
    }
    fn height(&self) -> f32 {
        crate::menu::height(&self.entries(), ROW_H)
    }
    /// The rows of submenu `item`.
    fn sub_rows(&self, item: LinkItem) -> Vec<SubRow> {
        match item {
            LinkItem::Copy => CopyItem::ALL.into_iter().map(SubRow::Copy).collect(),
            LinkItem::OpenIn => self.editors.iter().cloned().map(SubRow::App).chain([SubRow::Default]).collect(),
            _ => vec![],
        }
    }
    /// The rect that holds the menu and its open submenu.
    pub fn bounds(&self, viewport: (f32, f32)) -> Rect {
        let menu = Rect { x: self.x, y: self.y, w: MENU_W, h: self.height() };
        crate::menu::bounds(&self.entries(), self.sub.map(LinkItem::id), menu, SUB_W, ROW_H, viewport)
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
        // A web image's placeholder has its picture's menu.
        let address = address.strip_prefix(wheel_views::chat::LOAD_IMAGE).unwrap_or(address);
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
        let folder = place.as_ref().map(|p| p.2.clone()).unwrap_or_default();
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
        crate::menu::lines(&menu.entries())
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
    /// The open menu and its submenu, anchored at the press that opened it.
    pub fn link_menu_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let menu = self.link_menu.clone()?;
        let items = menu.entries();
        let drawn = super::menu::Drawn { items: &items, x: menu.x, y: menu.y, look: LOOK, sub: menu.sub.map(LinkItem::id), owner: &menu.agent, prefix: "link-menu" };
        let subs = menu.items();
        Some(self.menu_overlay(drawn, std::rc::Rc::new(|this, id, cx| {
            this.run_link_action(id, cx);
        }), std::rc::Rc::new(move |this, sub| this.show_link_sub(sub.and_then(|id| subs.iter().find(|i| i.id() == id).copied()))), cx))
    }
    /// The link menu for `/state`: what is open, its rows and submenus as drawn, and what its last
    /// item did.
    pub fn link_menu_json(&self) -> Value {
        let open = self.link_menu.as_ref().map(|m| {
            let subs: serde_json::Map<String, Value> = m.entries().iter().filter(|i| i.opens()).map(|i| (i.id.clone(), json!(crate::menu::lines(&i.children)))).collect();
            let r = m.bounds(self.win.viewport);
            json!({"agent": m.agent, "kind": if m.web() { "web" } else { "file" }, "remote": m.remote, "link": match &m.linked { Linked::File(p) | Linked::Web(p) => p }, "folder": m.folder,
                "frame": [m.x, m.y, MENU_W, m.height()], "bounds": [r.x, r.y, r.w, r.h], "sub": m.sub.map(|s| s.id()), "items": self.link_menu_lines(m), "submenus": subs,
                "editors": m.editors.iter().map(|a| json!({"name": a.name, "bundle": a.bundle})).collect::<Vec<_>>()})
        });
        json!({"open": open, "last": self.links.menu_last})
    }
}

/// An edit tool call's right-click and control-click open the link menu for its file.
pub(super) fn edit_presses(el: gpui::Div, agent: &str, path: &str, client: gpui::WeakEntity<Client>) -> gpui::Div {
    let open = move |agent: String, path: String, control: bool| {
        let client = client.clone();
        move |e: &MouseDownEvent, _: &mut gpui::Window, cx: &mut gpui::App| {
            if control && !e.modifiers.control {
                return;
            }
            let _ = client.update(cx, |this, cx| {
                if this.open_edit_menu(&agent, &path, f32::from(e.position.x), f32::from(e.position.y)) {
                    cx.stop_propagation();
                    cx.notify();
                }
            });
        }
    };
    el.on_mouse_down(MouseButton::Right, open(agent.to_owned(), path.to_owned(), false))
        .on_mouse_down(MouseButton::Left, open(agent.to_owned(), path.to_owned(), true))
}
