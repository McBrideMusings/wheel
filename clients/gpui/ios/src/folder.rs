//! The folder sheet an empty pane's folder line opens (`apple/iOS/Sources/NewSpaceSheet.swift`):
//! recent folders and the Mac's browsing roots, a search over them scored as the Mac palette's New
//! Space mode scores (core's `command_palette::new_space_rows`), a tap on a folder opening its
//! subfolders, and "Use this folder" on any level choosing it.
use crate::{
    app::{Phone, plugin_key},
    sheet::{Detent, Page, Sheet},
};
use gpui::{AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px, rgb};
use gpui_component::input::{Input, InputEvent, InputState};
use std::collections::HashMap;
use wheel_gpui_core::{
    command_palette::{self, Item, Listing},
    racks,
};
use wheel_proto::{ClientMsg, DirEntry, RecentDir};

/// What the folder sheet knows: its search field, the recent folders and roots wheeld listed, each
/// folder's subfolders, and the requests still out.
#[derive(Default)]
pub struct Folders {
    pub field: Option<Entity<InputState>>,
    pub recents: Vec<RecentDir>,
    pub roots: Vec<String>,
    pub listings: HashMap<String, Listing>,
    pub reqs: HashMap<u64, Ask>,
}

/// What a folder request asked.
#[derive(Clone, Debug)]
pub enum Ask {
    Recent,
    Roots,
    List(String),
}

impl Phone {
    /// Open the folder sheet for empty pane `pane`, asking for the recent folders and the roots.
    pub(crate) fn open_folders(&mut self, server: usize, pane: &str, window: &mut Window, cx: &mut Context<Self>) {
        // The picker's keyboard goes down; the sheet's search takes it only when tapped.
        window.blur();
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("Search folders"));
        cx.subscribe_in(&field, window, move |this, field, event: &InputEvent, _, cx| {
            if let InputEvent::Change = event {
                let query = field.read(cx).value().to_string();
                // A path query lists that folder's subfolders: ask for them.
                if let Some((parent, _)) = command_palette::split_path(&query) {
                    let key = command_palette::listing_key(&parent);
                    if !this.folders.listings.contains_key(&key) {
                        this.ask_dir_list(server, &key);
                    }
                }
                cx.notify();
            }
        })
        .detach();
        self.folders = Folders { field: Some(field), ..Default::default() };
        let (recent, roots) = (self.req(), self.req());
        self.folders.reqs.insert(recent, Ask::Recent);
        self.folders.reqs.insert(roots, Ask::Roots);
        if let Some(remote) = self.remotes.get(server) {
            remote.send(&ClientMsg::DirRecent { req: Some(recent) });
            remote.send(&ClientMsg::DirRoots { req: Some(roots) });
        }
        self.open_sheet(Sheet::Folder { server, pane: pane.to_owned(), path: vec![] }, cx);
    }

    fn ask_dir_list(&mut self, server: usize, path: &str) {
        if self.folders.reqs.values().any(|a| matches!(a, Ask::List(p) if p == path)) {
            return;
        }
        let req = self.req();
        self.folders.reqs.insert(req, Ask::List(path.to_owned()));
        if let Some(remote) = self.remotes.get(server) {
            remote.send(&ClientMsg::DirList { req: Some(req), path: path.to_owned() });
        }
    }

    /// wheeld's answer to a folder request; false when the request was not the sheet's.
    pub(crate) fn on_folders(&mut self, server: usize, message: &wheel_proto::ServerMsg) -> bool {
        use wheel_proto::ServerMsg;
        let req = match message {
            ServerMsg::DirRecent { req, .. } | ServerMsg::DirRoots { req, .. } | ServerMsg::DirList { req, .. } => *req,
            _ => return false,
        };
        let Some(ask) = self.folders.reqs.remove(&req) else { return false };
        match (ask, message) {
            (Ask::Recent, ServerMsg::DirRecent { dirs, .. }) => {
                log::info!("wheel-ios: folders: {} recent", dirs.len());
                self.folders.recents = dirs.clone();
            }
            (Ask::Roots, ServerMsg::DirRoots { roots, .. }) => {
                log::info!("wheel-ios: folders: roots {roots:?}");
                self.folders.roots = roots.clone();
                for root in roots {
                    self.ask_dir_list(server, root);
                }
            }
            (Ask::List(parent), ServerMsg::DirList { path, dirs, error, .. }) => {
                log::info!("wheel-ios: folders: {parent} -> {path}: {} folders{}", dirs.len(), error.as_deref().map(|e| format!(", error {e}")).unwrap_or_default());
                self.folders.listings.insert(command_palette::listing_key(&parent), Listing { path: path.clone(), dirs: dirs.clone(), error: error.clone() });
            }
            _ => {}
        }
        true
    }

    /// The sheet: the search and the lists at its root, a folder's subfolders on each level below.
    pub(crate) fn folder_sheet(&mut self, server: usize, pane: &str, path: &[String], cx: &mut Context<Self>) -> Page {
        match path.last() {
            Some(folder) => {
                let folder = folder.clone();
                self.ask_dir_list(server, &folder);
                (command_palette::last_component(&folder).to_owned(), true, Detent::Large, self.folder_level(server, pane, &folder, cx).into_any_element())
            }
            None => ("Folder".into(), false, Detent::Large, self.folder_root(server, cx).into_any_element()),
        }
    }

    fn folder_root(&self, server: usize, cx: &mut Context<Self>) -> gpui::Div {
        let query = self.folders.field.as_ref().map(|f| f.read(cx).value().trim().to_owned()).unwrap_or_default();
        let sections: Vec<(&str, Vec<Item>)> = if query.is_empty() {
            let mut seen = std::collections::HashSet::new();
            let mut recents: Vec<&RecentDir> = self.folders.recents.iter().collect();
            recents.sort_by_key(|r| std::cmp::Reverse(r.opened_ms));
            let recents = recents.into_iter().filter(|r| seen.insert(r.dir.clone())).map(|r| Item::Folder { path: r.dir.clone() }).collect();
            let roots = self.folders.roots.iter().map(|r| Item::Folder { path: r.clone() }).collect();
            vec![("Recent", recents), ("Folders", roots)]
        } else {
            let rows = command_palette::new_space_rows(&[], &self.folders.recents, &self.folders.roots, &self.folders.listings, &query);
            vec![("Matches", rows.into_iter().map(|r| r.item).collect())]
        };
        let mut body = div().flex().flex_col().pb(px(24.));
        if let Some(field) = &self.folders.field {
            body = body.child(
                div().mx(px(16.)).my(px(10.)).h(px(36.)).px(px(10.)).rounded(px(10.)).bg(rgb(racks::SURFACE_CONTROL)).flex().items_center().gap(px(6.))
                    .child(self.symbol("magnifyingglass", 15., racks::TEXT_SECONDARY))
                    .child(div().flex_1().min_w_0().child(Input::new(field).appearance(false))),
            );
        }
        let mut any = false;
        for (title, items) in sections.into_iter().filter(|(_, items)| !items.is_empty()) {
            any = true;
            body = body.child(div().px(px(32.)).pt(px(14.)).pb(px(6.)).text_size(px(13.)).text_color(rgb(racks::TEXT_SECONDARY)).child(title.to_uppercase()));
            body = body.child(self.folder_card(server, items, cx));
        }
        if !any {
            let text = if query.is_empty() { "Looking for folders on your Mac…" } else { "No folder matches." };
            body = body.child(div().mx(px(16.)).p(px(16.)).rounded(px(10.)).bg(rgb(racks::SURFACE_CARD)).text_color(rgb(racks::TEXT_SECONDARY)).child(text));
        }
        body
    }

    /// One inset card of folder rows; a tap opens a folder's own level.
    fn folder_card(&self, server: usize, items: Vec<Item>, cx: &mut Context<Self>) -> gpui::Div {
        let open_dirs: Vec<String> = self.remotes.get(server).map(|r| r.layout.spaces.iter().flat_map(|s| s.dirs.values().cloned()).collect()).unwrap_or_default();
        let mut card = div().mx(px(16.)).rounded(px(10.)).bg(rgb(racks::SURFACE_CARD)).flex().flex_col().overflow_hidden();
        let items = items.into_iter().filter(|i| matches!(i, Item::Folder { .. } | Item::Missing { .. }));
        for (i, item) in items.enumerate() {
            let row = div().px(px(16.)).py(px(10.)).flex().flex_row().items_center().gap(px(8.)).when(i > 0, |d| d.border_t(px(0.5)).border_color(rgb(racks::LINE_SEPARATOR)));
            card = card.child(match item {
                Item::Missing { path, .. } => row.child(div().text_color(rgb(racks::TEXT_SECONDARY)).child(format!("No folder at {path}"))).into_any_element(),
                Item::Folder { path } => {
                    let open = open_dirs.contains(&path);
                    let target = path.clone();
                    row.id(gpui::ElementId::Name(format!("folder {path}").into()))
                        .child(
                            div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                                .child(div().truncate().text_color(rgb(racks::TEXT_PRIMARY)).child(command_palette::last_component(&path).to_owned()))
                                .child(div().truncate().text_size(px(12.)).text_color(rgb(racks::TEXT_SECONDARY)).child(if open { format!("open · {path}") } else { path.clone() })),
                        )
                        .child(self.symbol("chevron.right", 13., racks::TEXT_TERTIARY))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            log::info!("wheel-ios: folders: browse {target}");
                            if let Some(Sheet::Folder { path, .. }) = &mut this.sheet {
                                path.push(target.clone());
                            }
                            cx.notify();
                        }))
                        .into_any_element()
                }
                _ => div().into_any_element(),
            });
        }
        card
    }

    fn folder_level(&self, server: usize, pane: &str, folder: &str, cx: &mut Context<Self>) -> gpui::Div {
        let listing = self.folders.listings.get(&command_palette::listing_key(folder));
        let mut list = div().flex().flex_col().pt(px(10.)).pb(px(12.));
        match listing {
            None => list = list.child(div().p(px(16.)).flex().justify_center().child(div().size(px(18.)).child(wheel_views::status::drawn_arc(racks::TEXT_SECONDARY)))),
            Some(listing) => {
                let note = listing.error.clone().or_else(|| listing.dirs.is_empty().then(|| "No subfolders".to_owned()));
                if let Some(note) = note {
                    list = list.child(div().mx(px(16.)).p(px(16.)).rounded(px(10.)).bg(rgb(racks::SURFACE_CARD)).text_color(rgb(racks::TEXT_SECONDARY)).child(note));
                }
                let dirs: Vec<Item> = listing.dirs.iter().map(|d: &DirEntry| Item::Folder { path: d.path.clone() }).collect();
                if !dirs.is_empty() {
                    list = list.child(self.folder_card(server, dirs, cx));
                }
            }
        }
        let (pane, chosen) = (pane.to_owned(), folder.to_owned());
        div().size_full().flex().flex_col()
            .child(div().id("folder level").flex_1().min_h_0().overflow_y_scroll().child(list))
            .child(
                div().flex_none().p(px(16.)).bg(rgb(racks::SURFACE_BAR)).child(
                    div().id("use folder").h(px(50.)).rounded_full().bg(rgb(racks::ACCENT)).flex().items_center().justify_center()
                        .text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(0xFFFFFF)).child("Use this folder")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_pane_dir(server, &pane, &chosen);
                            this.close_sheet();
                            cx.notify();
                        })),
                ),
            )
    }

    /// Set empty pane `pane`'s folder; the next layout carries it and its picker lists that folder's project.
    fn set_pane_dir(&mut self, server: usize, pane: &str, dir: &str) {
        let dir = dir.trim();
        if dir.is_empty() {
            return;
        }
        log::info!("wheel-ios: pane {pane} folder {dir}");
        let req = self.req();
        if let Some(remote) = self.remotes.get(server) {
            self.menu_reqs.insert(req);
            remote.send(&ClientMsg::PaneSetDir { req: Some(req), pane: pane.to_owned(), dir: dir.to_owned() });
        }
        if let Some(picker) = self.pickers.get_mut(&plugin_key(server, pane)) {
            picker.asked = false;
        }
    }
}
