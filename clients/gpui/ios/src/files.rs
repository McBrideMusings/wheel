//! A Files pane's page (ADR-0068): the folder's tree, and a file's viewer over it once one is
//! open. The model is core's `files`, the Mac's too; this draws it as WheelUI's phone page does
//! (R-Files) and holds the editor.
use crate::app::{plugin_key, Phone};
use crate::native::{self, AlertButton};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString, Window};
use gpui_component::input::{Input, InputEvent, InputState};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use wheel_gpui_core::files::{self, Doc, Folder, RowKind, Shows};
use wheel_gpui_core::layout::Leaf;
use wheel_gpui_core::markdown::{self, Block};
use wheel_gpui_core::racks;
use wheel_proto::fetch::{Ask, Reply};
use wheel_proto::{ClientMsg, ServerMsg};
use wheel_views::chat::{blocks_el, Texts};

/// R-Files: the tree's margins, its 40 pt rows and their insides.
const SIDE: f32 = 8.;
const TOP: f32 = 4.;
const ROW_GAP: f32 = 2.;
const ROW_SIDE: f32 = 12.;
const ROW_RADIUS: f32 = 12.;
const INDENT: f32 = 18.;
const CHEVRON: f32 = 12.;
const ICON: f32 = 16.;
const ROW: f32 = 40.;
const HIT: f32 = 44.;
/// The viewer's top line: back, the file's name, the Markdown toggle and Save.
const BAR: f32 = 44.;
const BAR_ICON: f32 = 18.;

/// Every Files pane the phone's servers hold, and the requests waiting on wheeld.
#[derive(Default)]
pub struct PhoneFiles {
    pub pages: HashMap<String, FilesPage>,
    /// `fs_list` requests by id: the page and the folder asked for.
    lists: HashMap<u64, (String, String)>,
    /// `fs_set_root` requests by id: the page asked.
    roots: HashMap<u64, String>,
    /// Counts each server's connections: a watch lives on one, and an answer from a dropped one is ignored.
    connections: HashMap<usize, u64>,
    /// The panes with unsaved edits last reported to each server (`panes_dirty`), and on which connection.
    dirty_sent: HashMap<usize, (u64, Vec<String>)>,
}

pub struct FilesPage {
    pub(crate) server: usize,
    pane: String,
    pub(crate) folder: Folder,
    pub(crate) doc: Option<Doc>,
    editor: Option<Entity<InputState>>,
    diff_view: Option<Entity<InputState>>,
    /// The tree shows over the open file.
    browsing: bool,
    /// The tree shows once the save on its way lands: Back's Save.
    browse_when_saved: bool,
    path_field: Option<Entity<InputState>>,
    typing_path: bool,
    /// The Markdown last drawn and its blocks, parsed again only when the text changes.
    drawn_md: Option<(String, Rc<Vec<Block>>)>,
}

impl FilesPage {
    fn new(server: usize, pane: &str, root: String, free: bool, file: Option<String>) -> Self {
        FilesPage { server, pane: pane.to_owned(), folder: Folder::new(root, free, file), doc: None, editor: None, diff_view: None, browsing: false, browse_when_saved: false, path_field: None, typing_path: false, drawn_md: None }
    }
}

impl Phone {
    /// Keep a page for every Files pane the servers hold; on a new connection watch each one's
    /// folder, list it and read its open file again.
    pub(crate) fn tick_files(&mut self, cx: &mut Context<Self>) {
        let mut shown = vec![];
        for (server, remote) in self.remotes.iter().enumerate() {
            for leaf in remote.layout.spaces.iter().flat_map(|s| s.all()).filter(|l| l.kind == "files") {
                if let Some((root, file, free)) = leaf.files.clone() {
                    let file = file.map(|f| f.strip_prefix(&format!("{root}/")).map(str::to_owned).unwrap_or(f));
                    shown.push((server, leaf.id.clone(), root, file, free));
                }
            }
        }
        let keys: Vec<String> = shown.iter().map(|(s, p, ..)| plugin_key(*s, p)).collect();
        self.files.pages.retain(|k, _| keys.contains(k));
        for (server, pane, root, file, free) in shown {
            let key = plugin_key(server, &pane);
            let same = self.files.pages.get(&key).is_some_and(|p| p.folder.root == root && p.folder.file == file && p.folder.free == free);
            if !same {
                log::info!("wheel-ios: files {key}: shows {root}{}", file.as_deref().map(|f| format!(" file {f}")).unwrap_or_default());
                self.files.pages.insert(key.clone(), FilesPage::new(server, &pane, root, free, file.clone()));
            }
            let remote = &self.remotes[server];
            let connection = self.files.connections.get(&server).copied().unwrap_or_default();
            let up = remote.up && remote.offer.as_ref().is_some_and(|o| o.has("fs_watch"));
            if !up || self.files.pages[&key].folder.watched == Some(connection) {
                continue;
            }
            self.files.pages.get_mut(&key).expect("inserted above").folder.watched = Some(connection);
            let req = self.req();
            self.remotes[server].send(&ClientMsg::FsWatch { req: Some(req), pane: pane.clone() });
            match &file {
                None => {
                    let page = &self.files.pages[&key];
                    let listed: BTreeSet<String> = page.folder.listings.keys().cloned().chain([String::new()]).collect();
                    for dir in listed {
                        self.files_list(&key, &dir);
                    }
                    // An open file may have changed while the connection was down.
                    if self.files.pages[&key].doc.is_some() {
                        self.files_reread(&key, cx);
                    }
                }
                // A one-file pane opens its file; on a new connection, reads it again.
                Some(file) => match self.files.pages[&key].doc {
                    None => self.files_open(&key, file, cx),
                    Some(_) => self.files_reread(&key, cx),
                },
            }
        }
        let due: Vec<String> = self.files.pages.iter().filter(|(_, p)| p.doc.as_ref().is_some_and(|d| d.asked_again && !d.reading && !d.saving)).map(|(k, _)| k.clone()).collect();
        for key in due {
            self.files_after_read(&key, cx);
        }
        self.files_report_dirty();
    }

    /// wheeld holds no editor text, so it learns which panes `wheel pane close` must refuse.
    fn files_report_dirty(&mut self) {
        for (server, remote) in self.remotes.iter().enumerate() {
            if !remote.up || !remote.offer.as_ref().is_some_and(|o| o.has("panes_dirty")) {
                continue;
            }
            let connection = self.files.connections.get(&server).copied().unwrap_or_default();
            let mut dirty: Vec<String> = self.files.pages.values().filter(|p| p.server == server && p.doc.as_ref().is_some_and(|d| d.dirty)).map(|p| p.pane.clone()).collect();
            dirty.sort();
            if self.files.dirty_sent.get(&server) != Some(&(connection, dirty.clone())) {
                self.next_req += 1;
                remote.send(&ClientMsg::PanesDirty { req: Some(self.next_req), panes: dirty.clone() });
                self.files.dirty_sent.insert(server, (connection, dirty));
            }
        }
    }

    /// A new connection to `server`: its watches are gone, and its reads and saves never answer,
    /// so each is asked again.
    pub(crate) fn files_up(&mut self, server: usize) {
        *self.files.connections.entry(server).or_default() += 1;
        let prefix = format!("{server}/");
        self.files.lists.retain(|_, (key, _)| !key.starts_with(&prefix));
        self.files.roots.retain(|_, key| !key.starts_with(&prefix));
        for page in self.files.pages.values_mut().filter(|p| p.server == server) {
            page.folder.watched = None;
            page.browse_when_saved = false;
            if let Some(doc) = page.doc.as_mut() {
                doc.reconnected();
            }
        }
    }

    fn files_list(&mut self, key: &str, dir: &str) {
        let Some(page) = self.files.pages.get(key) else { return };
        let (server, pane) = (page.server, page.pane.clone());
        let req = self.req();
        self.files.lists.insert(req, (key.to_owned(), dir.to_owned()));
        self.remotes[server].send(&ClientMsg::FsList { req: Some(req), pane, path: dir.to_owned() });
    }

    /// wheeld's `fs_list`, `fs_changed`, and its answer to `fs_set_root`. Returns whether the message was one of these.
    pub(crate) fn on_files_message(&mut self, server: usize, message: &ServerMsg) -> bool {
        match message {
            ServerMsg::FsList { req, path, entries, error, .. } => {
                let Some((key, _)) = self.files.lists.remove(req) else { return false };
                let Some(page) = self.files.pages.get_mut(&key) else { return true };
                page.folder.listed(path, entries, error.as_deref());
                log::info!("wheel-ios: files {key}: listed {path:?}: {} entries{}", entries.len(), error.as_deref().map(|e| format!(", {e}")).unwrap_or_default());
                true
            }
            ServerMsg::FsChanged { pane, paths } => {
                let key = plugin_key(server, pane);
                let Some(page) = self.files.pages.get_mut(&key) else { return false };
                let relist = page.folder.touched(paths);
                // The open file is read again on the next frame, or after a read or save on its way.
                if let Some(doc) = page.doc.as_mut().filter(|d| d.changed_by(paths)) {
                    doc.asked_again = true;
                }
                log::info!("wheel-ios: files {key}: changed {paths:?}");
                for dir in relist {
                    self.files_list(&key, &dir);
                }
                true
            }
            ServerMsg::Ok { req } => {
                let Some(key) = self.files.roots.remove(req) else { return false };
                if let Some(page) = self.files.pages.get_mut(&key) {
                    page.folder.path_error = None;
                    page.typing_path = false;
                }
                log::info!("wheel-ios: files {key}: root changed");
                true
            }
            ServerMsg::Error { req: Some(req), message, .. } => {
                let Some(key) = self.files.roots.remove(req) else { return false };
                log::info!("wheel-ios: files {key}: root refused: {message}");
                if let Some(page) = self.files.pages.get_mut(&key) {
                    page.folder.path_error = Some(message.clone());
                }
                true
            }
            _ => false,
        }
    }

    /// Ask wheeld to show `path` as the pane's folder: absolute, `~`, or read against the folder
    /// shown now (`..` is up one). The page changes when the layout follows.
    fn files_set_root(&mut self, key: &str, path: &str) {
        let Some(page) = self.files.pages.get_mut(key) else { return };
        let server = page.server;
        if !self.remotes[server].offer.as_ref().is_some_and(|o| o.has("fs_set_root")) {
            page.folder.path_error = Some("This server cannot change a Files pane's folder; restart it to update.".into());
            return;
        }
        let pane = page.pane.clone();
        let req = self.req();
        self.files.roots.insert(req, key.to_owned());
        log::info!("wheel-ios: files {key}: set root {path:?}");
        self.remotes[server].send(&ClientMsg::FsSetRoot { req: Some(req), pane, path: path.to_owned() });
    }

    /// A tap on a tree row: a folder opens or closes; the open file shows again as it was; another file opens.
    pub(crate) fn files_tap(&mut self, key: &str, path: &str, folder: bool, cx: &mut Context<Self>) {
        let Some(page) = self.files.pages.get_mut(key) else { return };
        if folder {
            let (open, unlisted) = page.folder.toggle(path);
            log::info!("wheel-ios: files {key}: {} {path}", if open { "expand" } else { "collapse" });
            if unlisted {
                self.files_list(key, path);
            }
            return;
        }
        if page.doc.as_ref().is_some_and(|d| d.path == path && !matches!(d.shows, Shows::Failed(_))) {
            page.browsing = false;
            log::info!("wheel-ios: files {key}: back to {path}");
            return;
        }
        self.files_open(key, path, cx);
    }

    /// Open `path`, relative to the pane's folder, in the viewer: read it from wheeld.
    fn files_open(&mut self, key: &str, path: &str, cx: &mut Context<Self>) {
        let Some(page) = self.files.pages.get_mut(key) else { return };
        if let Some(line) = page.doc.as_mut().and_then(|d| d.hold_for(path)) {
            log::info!("wheel-ios: files {key}: {line}");
            return;
        }
        let doc = Doc::new(path, page.folder.size_of(path));
        let ask = doc.first_read(&page.pane);
        page.doc = Some(doc);
        page.editor = None;
        page.diff_view = None;
        page.drawn_md = None;
        page.browsing = false;
        log::info!("wheel-ios: files {key}: open {path}");
        self.files_get(key, ask, false, cx);
    }

    /// Read the open file again after a change on disk, unless it is still the version held.
    fn files_reread(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(page) = self.files.pages.get_mut(key) else { return };
        let pane = page.pane.clone();
        let Some(ask) = page.doc.as_mut().and_then(|d| d.reread(&pane)) else { return };
        self.files_get(key, ask, true, cx);
    }

    fn files_get(&mut self, key: &str, ask: Ask, again: bool, cx: &mut Context<Self>) {
        let Some(page) = self.files.pages.get(key) else { return };
        let server = page.server;
        let (endpoint, connection, key, path) = (self.remotes[server].endpoint.clone(), self.files.connections.get(&server).copied().unwrap_or_default(), key.to_owned(), ask.path.clone());
        cx.spawn(async move |this, cx| {
            let answer = cx.background_spawn(async move {
                // An empty file has no first byte to range over: it is read whole.
                match endpoint.fetch(&ask) {
                    Ok(reply) if reply.status == 416 => endpoint.fetch(&Ask { range: None, ..ask }),
                    answer => answer,
                }
            }).await;
            let _ = this.update(cx, |this, cx| {
                if this.files.connections.get(&server).copied().unwrap_or_default() == connection {
                    this.on_files_read(&key, &path, answer, again, cx);
                    this.files_after_read(&key, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn on_files_read(&mut self, key: &str, path: &str, answer: Result<Reply, String>, again: bool, cx: &mut Context<Self>) {
        let Some(page) = self.files.pages.get_mut(key) else { return };
        let Some(doc) = page.doc.as_mut().filter(|d| d.path == path) else { return };
        let line = if again {
            let editor = page.editor.clone();
            let reread = doc.reread_answer(answer, |text| editor.as_ref().map(|e| e.read(cx).value().as_ref() == text));
            if reread.drop_editor {
                page.editor = None;
            }
            reread.line
        } else {
            Some(doc.read(answer))
        };
        if let Some(line) = line {
            log::info!("wheel-ios: files {key}: {line}");
        }
    }

    /// A read or save ended: a change that arrived during it asks again now.
    fn files_after_read(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.files.pages.get_mut(key).and_then(|p| p.doc.as_mut()).is_some_and(|d| d.due()) {
            self.files_reread(key, cx);
        }
    }

    /// Save the open file: the editor's whole text, guarded by the version read.
    fn files_save(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(page) = self.files.pages.get_mut(key) else { return false };
        let Some(doc) = page.doc.as_mut() else { return false };
        let text = page_text_in(&page.editor, cx);
        let write = match doc.save(&page.pane, page.editor.is_some(), &text) {
            Ok(write) => write,
            Err(line) => {
                log::info!("wheel-ios: files {key}: {line}");
                return false;
            }
        };
        let server = page.server;
        let (endpoint, connection, key, path) = (self.remotes[server].endpoint.clone(), self.files.connections.get(&server).copied().unwrap_or_default(), key.to_owned(), doc.path.clone());
        let started = std::time::Instant::now();
        cx.spawn(async move |this, cx| {
            let answer = cx.background_spawn(async move { endpoint.put(write) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.files.connections.get(&server).copied().unwrap_or_default() == connection {
                    this.on_files_saved(&key, &path, text, answer, started, cx);
                    this.files_after_read(&key, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        true
    }

    fn on_files_saved(&mut self, key: &str, path: &str, text: String, answer: Result<Reply, String>, started: std::time::Instant, cx: &mut Context<Self>) {
        let Some(page) = self.files.pages.get_mut(key) else { return };
        let Some(doc) = page.doc.as_mut().filter(|d| d.path == path) else { return };
        let editor = page.editor.clone();
        let (line, reread) = doc.saved(answer, text, |text| editor.as_ref().map(|e| e.read(cx).value().as_ref() == text), started.elapsed().as_millis());
        log::info!("wheel-ios: files {key}: {line}");
        if std::mem::take(&mut page.browse_when_saved) && !doc.dirty && !doc.saving {
            page.browsing = true;
        }
        if reread {
            self.files_reread(key, cx);
        }
    }

    /// Back from the viewer to the tree; unsaved edits are saved or dropped first, never by the tap.
    fn files_back(&mut self, key: &str) {
        let Some(page) = self.files.pages.get_mut(key) else { return };
        let Some(doc) = page.doc.as_ref() else { return };
        if !doc.dirty {
            page.browsing = true;
            log::info!("wheel-ios: files {key}: tree over {}", doc.path);
            return;
        }
        let (server, pane) = (page.server, page.pane.clone());
        let title = format!("{} has unsaved edits", files::name_of(&doc.path));
        native::alert(&format!("files:{server}:{pane}"), &title, "", true, None, &[
            AlertButton { id: "save", title: "Save", style: 0 },
            AlertButton { id: "discard", title: "Discard Edits", style: 2 },
            AlertButton { id: "cancel", title: "Cancel", style: 1 },
        ]);
    }

    /// The answer to Back's question about unsaved edits.
    pub(crate) fn files_picked(&mut self, server: usize, pane: &str, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let key = plugin_key(server, pane);
        match id {
            "save" => {
                if self.files_save(&key, cx) {
                    if let Some(page) = self.files.pages.get_mut(&key) {
                        page.browse_when_saved = true;
                    }
                }
            }
            "discard" => {
                let Some(page) = self.files.pages.get_mut(&key) else { return };
                let Some(doc) = page.doc.as_mut() else { return };
                // Back to the text last read or saved.
                doc.dirty = false;
                doc.conflict = None;
                doc.diff = None;
                doc.note = None;
                doc.asked = None;
                let saved = doc.saved.clone();
                if let Some(editor) = page.editor.clone() {
                    editor.update(cx, |s, cx| s.set_value(saved, window, cx));
                }
                page.browsing = true;
                log::info!("wheel-ios: files {key}: discarded edits");
            }
            _ => {}
        }
    }

    /// A check's hook: `files-type:<text>` puts `text` at the end of the open file's editor, `files-save` saves it.
    pub(crate) fn files_hook(&mut self, server: usize, pane: &str, hook: &str, window: &mut Window, cx: &mut Context<Self>) {
        let key = plugin_key(server, pane);
        // Until the file is read and its editor made, the hook waits for a later frame.
        let Some(editor) = self.files.pages.get(&key).and_then(|p| p.editor.clone()) else {
            self.start_menu.push(hook.to_owned());
            return;
        };
        if hook == "files-save" {
            self.files_save(&key, cx);
            return;
        }
        let text = format!("{}{}", editor.read(cx).value(), &hook["files-type:".len()..]);
        editor.update(cx, |s, cx| s.set_value(text.clone(), window, cx));
        if let Some(doc) = self.files.pages.get_mut(&key).and_then(|p| p.doc.as_mut()) {
            doc.dirty = text != doc.saved;
        }
        log::info!("wheel-ios: files {key}: typed {} characters", hook.len() - "files-type:".len());
    }

    /// The page a Files pane shows: its tree, or its open file's viewer.
    pub(crate) fn files_page(&mut self, server: usize, leaf: &Leaf, h: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let key = plugin_key(server, &leaf.id);
        let body = div().w_full().h(px(h - self.term_bottom(window))).bg(rgb(racks::BG_PANE)).flex().flex_col().overflow_hidden();
        let Some(page) = self.files.pages.get(&key) else {
            return body.child(note_line("Loading…"));
        };
        if page.doc.is_some() && !page.browsing {
            self.sync_editor(&key, window, cx);
            return body.child(self.viewer(&key, window, cx));
        }
        body.child(self.tree(&key, window, cx))
    }

    /// Make the open file's editor and put text read from wheeld into it; make the diff when asked.
    fn sync_editor(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.files.pages.get_mut(key) else { return };
        let Some(doc) = page.doc.as_mut() else { return };
        if !matches!(doc.shows, Shows::Text | Shows::Markdown) {
            return;
        }
        let editor = match &page.editor {
            Some(editor) => editor.clone(),
            None => {
                let language = doc.language.clone();
                let editor = cx.new(|cx| InputState::new(window, cx).code_editor(language).line_number(true).soft_wrap(false));
                let k = key.to_owned();
                cx.subscribe_in(&editor, window, move |this: &mut Self, input, event: &InputEvent, _, cx| {
                    if let InputEvent::Change = event
                        && let Some(page) = this.files.pages.get_mut(&k)
                        && page.editor.as_ref() == Some(input)
                        && let Some(doc) = page.doc.as_mut()
                    {
                        if let Some(diff) = doc.diff.as_mut() {
                            *diff = None;
                        }
                        let dirty = input.read(cx).value().as_ref() != doc.saved;
                        if dirty != doc.dirty {
                            doc.dirty = dirty;
                            cx.notify();
                        }
                    }
                })
                .detach();
                page.editor = Some(editor.clone());
                editor
            }
        };
        if let Some(text) = doc.pending.take() {
            editor.update(cx, |state, cx| state.set_value(text, window, cx));
        }
        if let (Some(shown), Some(theirs)) = (doc.diff.as_mut(), doc.conflict.as_ref()) {
            if shown.is_none() {
                let text = files::diff(&theirs.text, &editor.read(cx).value());
                let view = page.diff_view.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).code_editor("diff").line_number(false)));
                view.update(cx, |state, cx| state.set_value(text.clone(), window, cx));
                *shown = Some(text);
            }
        } else {
            doc.diff = None;
        }
    }

    /// The tree: the path bar when the pane may change its folder, then the rows.
    fn tree(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let page = &self.files.pages[key];
        let mut col = div().size_full().flex().flex_col();
        if page.folder.file.is_none() && page.folder.free {
            let bar = self.path_bar(key, window, cx);
            col = col.child(bar);
        }
        let page = &self.files.pages[key];
        let open = page.doc.as_ref().map(|d| d.path.clone());
        let mut list = div().id(SharedString::from(format!("files tree {key}"))).flex_1().min_h_0().overflow_y_scroll().px(px(SIDE)).pt(px(TOP)).flex().flex_col().gap(px(ROW_GAP));
        match (page.folder.listings.get(""), page.folder.errors.get("")) {
            (None, Some(error)) => list = list.child(note_line(error)),
            (None, None) => list = list.child(note_line("Loading…")),
            (Some(entries), _) if entries.is_empty() => list = list.child(note_line("Empty folder")),
            _ => {}
        }
        for row in page.folder.rows() {
            let selected = open.as_deref() == Some(row.path.as_str());
            list = list.child(self.tree_row(key, row, selected, cx));
        }
        col.child(list)
    }

    fn tree_row(&self, key: &str, row: files::Row, selected: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let left = ROW_SIDE + row.depth as f32 * INDENT;
        let line = div().h(px(ROW)).pl(px(left)).pr(px(ROW_SIDE)).flex().flex_row().items_center().gap(px(8.)).rounded(px(ROW_RADIUS)).when(selected, |d| d.bg(rgb(racks::SELECT_NAVY)));
        let name = |color: u32| div().flex_1().min_w_0().truncate().text_size(px(15.)).text_color(rgb(color)).child(row.name.clone());
        match row.kind {
            RowKind::Note => line.child(div().w(px(CHEVRON))).child(name(racks::TEXT_TERTIARY)).into_any_element(),
            RowKind::Folder { open } => {
                let (k, path) = (key.to_owned(), row.path.clone());
                line.id(SharedString::from(format!("file {}", row.path)))
                    .child(div().w(px(CHEVRON)).flex().justify_center().child(self.symbol(if open { "chevron.down" } else { "chevron.right" }, CHEVRON * 0.85, racks::TEXT_TERTIARY)))
                    .child(div().w(px(ICON)).flex().justify_center().child(self.symbol("folder", ICON * 0.85, racks::TEXT_SECONDARY)))
                    .child(name(racks::TEXT_PRIMARY))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.files_tap(&k, &path, true, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            }
            RowKind::File { .. } => {
                let (k, path) = (key.to_owned(), row.path.clone());
                line.id(SharedString::from(format!("file {}", row.path)))
                    .child(div().w(px(CHEVRON)))
                    .child(div().w(px(ICON)).flex().justify_center().child(self.symbol("doc", ICON * 0.85, racks::TEXT_TERTIARY)))
                    .child(name(racks::TEXT_PRIMARY))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.files_tap(&k, &path, false, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            }
            RowKind::Other => line
                .child(div().w(px(CHEVRON)))
                .child(div().w(px(ICON)).flex().justify_center().child(self.symbol("doc", ICON * 0.85, racks::TEXT_TERTIARY)))
                .child(name(racks::TEXT_TERTIARY))
                .into_any_element(),
        }
    }

    /// The folder shown, as a field to type or paste another into, and up one folder.
    fn path_bar(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let field = self.path_field(key, window, cx);
        let page = &self.files.pages[key];
        let root = page.folder.root.clone();
        let at_top = root == "/";
        let k = key.to_owned();
        let up = div().id("files up").w(px(HIT)).h(px(ROW)).flex().items_center().justify_center()
            .child(self.symbol("arrow.up", BAR_ICON, racks::TEXT_PRIMARY))
            .when(at_top, |d| d.opacity(0.3))
            .when(!at_top, |d| d.on_click(cx.listener(move |this, _, _, cx| {
                this.files_set_root(&k, "..");
                cx.notify();
            })));
        let capsule = div().flex_1().min_w_0().h(px(ROW)).px(px(ROW_SIDE)).rounded_full().bg(rgb(racks::SURFACE_CONTROL)).flex().flex_row().items_center().gap(px(8.)).text_size(px(15.));
        let path = if page.typing_path {
            capsule.child(div().flex_1().min_w_0().child(Input::new(&field).appearance(false))).into_any_element()
        } else {
            let name = match files::name_of(&root) {
                "" => "/".to_owned(),
                name => name.to_owned(),
            };
            let above = files::parent(&root).to_owned();
            let k = key.to_owned();
            capsule.id("files path")
                .child(div().flex_none().text_color(rgb(racks::TEXT_PRIMARY)).child(name))
                .child(div().flex_1().min_w_0().overflow_hidden().text_color(rgb(racks::TEXT_TERTIARY)).whitespace_nowrap().flex().justify_end().child(above))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let Some(page) = this.files.pages.get_mut(&k) else { return };
                    page.typing_path = true;
                    if let Some(field) = page.path_field.clone() {
                        let root = page.folder.root.clone();
                        field.update(cx, |s, cx| {
                            s.set_value(root, window, cx);
                            s.focus(window, cx);
                        });
                    }
                    cx.notify();
                }))
                .into_any_element()
        };
        div().px(px(SIDE)).flex().flex_col().gap(px(2.))
            .child(div().flex().flex_row().items_center().gap(px(4.)).child(up).child(path))
            .children(page.folder.path_error.clone().map(|e| div().px(px(ROW_SIDE)).text_size(px(racks::size::CAPTION)).text_color(rgb(racks::STOPPED)).child(e)))
    }

    fn path_field(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(field) = self.files.pages.get(key).and_then(|p| p.path_field.clone()) {
            return field;
        }
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("Folder on this machine"));
        let k = key.to_owned();
        cx.subscribe_in(&field, window, move |this, field, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => {
                let typed = field.read(cx).value().trim().to_owned();
                if typed.is_empty() {
                    if let Some(page) = this.files.pages.get_mut(&k) {
                        page.typing_path = false;
                    }
                } else {
                    this.files_set_root(&k, &typed);
                }
                window.blur();
                cx.notify();
            }
            InputEvent::Blur => {
                if let Some(page) = this.files.pages.get_mut(&k) {
                    page.typing_path = false;
                }
                cx.notify();
            }
            _ => {}
        })
        .detach();
        if let Some(page) = self.files.pages.get_mut(key) {
            page.path_field = Some(field.clone());
        }
        field
    }

    /// The open file: its bar, the line about a change on disk under edits, a note, and the file.
    fn viewer(&mut self, key: &str, _window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let page = &self.files.pages[key];
        let doc = page.doc.as_ref().expect("the viewer shows an open file");
        let name = files::name_of(&doc.path).to_owned();
        let text_shown = matches!(doc.shows, Shows::Text | Shows::Markdown);
        let button = |id: &str, symbol: &str, on: bool, run: fn(&mut Self, &str, &mut Context<Self>)| {
            let k = key.to_owned();
            div().id(SharedString::from(format!("files {id}"))).w(px(HIT)).h(px(BAR)).flex().items_center().justify_center()
                .child(self.symbol(symbol, BAR_ICON, racks::TEXT_PRIMARY))
                .when(!on, |d| d.opacity(0.3))
                .when(on, |d| d.on_click(cx.listener(move |this, _, _, cx| {
                    run(this, &k, cx);
                    cx.notify();
                })))
        };
        let mut bar = div().h(px(BAR)).px(px(4.)).flex().flex_row().items_center().gap(px(4.));
        if page.folder.file.is_none() {
            bar = bar.child(button("back", "chevron.left", true, |this, k, _| this.files_back(k)));
        }
        bar = bar.child(div().flex_1().min_w_0().pl(px(8.)).truncate().text_size(px(17.)).font_weight(gpui::FontWeight::SEMIBOLD).child(format!("{name}{}", if doc.dirty { " •" } else { "" })));
        if doc.shows == Shows::Markdown {
            bar = bar.child(button("source", if doc.source { "doc.richtext" } else { "doc.plaintext" }, true, |this, k, _| {
                if let Some(line) = this.files.pages.get_mut(k).and_then(|p| p.doc.as_mut()).and_then(|d| d.toggle_source()) {
                    log::info!("wheel-ios: files {k}: {line}");
                }
            }));
        }
        if text_shown && doc.read_only {
            bar = bar.child(div().pr(px(12.)).text_size(px(racks::size::CAPTION)).text_color(rgb(racks::TEXT_SECONDARY)).child("Read-only: first 10 MB"));
        } else if text_shown {
            bar = bar.child(button("save", "square.and.arrow.down", doc.dirty && !doc.saving, |this, k, cx| {
                this.files_save(k, cx);
            }));
        }
        let mut col = div().size_full().flex().flex_col().child(bar);
        if doc.conflict.is_some() {
            let answer = |id: &str, label: &'static str, run: fn(&mut Self, &str, &mut Context<Self>)| {
                let k = key.to_owned();
                div().id(SharedString::from(format!("files {id}"))).px(px(10.)).h(px(32.)).flex().items_center().rounded_full().bg(rgb(racks::SURFACE_CONTROL))
                    .text_size(px(15.)).child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        run(this, &k, cx);
                        cx.notify();
                    }))
            };
            col = col.child(
                div().id("files conflict").px(px(16.)).py(px(6.)).bg(gpui::rgba(0xFFD60A33)).flex().flex_col().gap(px(6.))
                    .child(div().text_size(px(15.)).child("The file changed on disk under your edits."))
                    .child(div().flex().flex_row().gap(px(8.))
                        .child(answer("diff", if doc.diff.is_some() { "Hide Diff" } else { "Diff" }, |this, k, _| resolve_with(this, k, "diff")))
                        .child(answer("mine", "Keep Mine", |this, k, cx| {
                            resolve_with(this, k, "mine");
                            this.files_save(k, cx);
                        }))
                        .child(answer("theirs", "Take Theirs", |this, k, _| resolve_with(this, k, "theirs")))),
            );
        }
        if let Some(note) = doc.note.clone() {
            col = col.child(div().px(px(16.)).py(px(4.)).text_size(px(racks::size::CAPTION)).text_color(rgb(racks::TEXT_SECONDARY)).child(note));
        }
        let body = self.viewer_body(key, cx);
        col.child(div().flex_1().min_h_0().w_full().overflow_hidden().child(body))
    }

    fn viewer_body(&mut self, key: &str, cx: &mut Context<Self>) -> gpui::AnyElement {
        let page = &self.files.pages[key];
        let doc = page.doc.as_ref().expect("the viewer shows an open file");
        let shown_diff = doc.diff.as_ref().and_then(|d| d.as_ref()).and(page.diff_view.as_ref());
        let code = |view: &Entity<InputState>| Input::new(view).appearance(false).disabled(true).h_full().font_family("Menlo").text_size(px(13.)).into_any_element();
        match (&doc.shows, shown_diff) {
            (_, Some(view)) => code(view),
            (Shows::Loading, _) => note_line("Loading…").into_any_element(),
            (Shows::Failed(error), _) => div().p(px(16.)).text_color(rgb(racks::TEXT_SECONDARY)).child(error.clone()).into_any_element(),
            (Shows::Markdown, _) if !doc.source => {
                let text = page.editor.as_ref().map(|e| e.read(cx).value().to_string()).unwrap_or_else(|| doc.saved.clone());
                let dir = files::join(&page.folder.root, files::parent(&doc.path));
                self.markdown_el(key, &text, dir, cx)
            }
            (Shows::Text | Shows::Markdown, _) => match &page.editor {
                Some(editor) => Input::new(editor).appearance(false).disabled(doc.read_only).h_full().font_family("Menlo").text_size(px(13.)).into_any_element(),
                None => note_line("Loading…").into_any_element(),
            },
            (Shows::Image, _) => {
                let block = Block::Image { src: files::join(&page.folder.root, &doc.path), alt: files::name_of(&doc.path).to_owned() };
                div().id("files image").size_full().overflow_scroll().p(px(8.)).child(self.blocks(key, &[block], String::new(), cx)).into_any_element()
            }
            (Shows::Binary | Shows::QuickLook | Shows::Card, _) => self.file_card(doc, &page.folder).into_any_element(),
        }
    }

    fn markdown_el(&mut self, key: &str, text: &str, dir: String, cx: &mut Context<Self>) -> gpui::AnyElement {
        let page = self.files.pages.get_mut(key).expect("the viewer's page");
        let blocks = match &page.drawn_md {
            Some((drawn, blocks)) if drawn == text => blocks.clone(),
            _ => {
                let blocks = Rc::new(markdown::parse(text));
                page.drawn_md = Some((text.to_owned(), blocks.clone()));
                blocks
            }
        };
        div().id("files markdown").size_full().overflow_y_scroll().px(px(20.)).py(px(12.)).child(self.blocks(key, &blocks, dir, cx)).into_any_element()
    }

    /// Markdown blocks drawn as a reply draws them.
    fn blocks(&self, key: &str, blocks: &[Block], dir: String, cx: &mut Context<Self>) -> gpui::Div {
        let mut texts = Texts {
            body: wheel_gpui_core::racks::TEXT_PRIMARY,
            agent: format!("files:{key}"),
            pane: key.to_owned(),
            row: 0,
            next: 0,
            selection: None,
            hover: None,
            drawn: &self.drawn,
            pictures: &self.pictures,
            kept: None,
            overlays: vec![],
            last_layout: None, narrow: true, wraps: &self.wraps,
            images: &self.images,
            dir,
            diagrams: &self.diagrams,
            diagram: 0,
            charts: &self.charts,
            chart: 0,
            open_link: Self::link_opener(cx),
            look: Default::default(),
            symbols: &self.symbols,
            raster: crate::symbols::symbol,
        };
        blocks_el(blocks, &mut texts, &self.highlights, cx)
    }

    /// A file that is not text and not a picture: its name, size and kind.
    fn file_card(&self, doc: &Doc, folder: &Folder) -> gpui::Div {
        let name = files::name_of(&doc.path).to_owned();
        let extension = files::extension(&doc.path);
        let kind = if extension.is_empty() { "File".to_owned() } else { format!("{} file", extension.to_uppercase()) };
        let at = folder.listings.get(files::parent(&doc.path)).and_then(|l| l.iter().find(|e| e.name == name)).and_then(|e| e.modified);
        let row = |label: &str, value: String| div().flex().flex_row().gap(px(12.)).child(div().w(px(80.)).text_color(rgb(racks::TEXT_TERTIARY)).child(label.to_owned())).child(div().flex_1().min_w_0().child(value));
        div().p(px(20.)).flex().flex_col().items_center().gap(px(12.)).text_size(px(15.))
            .child(self.symbol("doc", 48., racks::TEXT_SECONDARY))
            .child(div().text_size(px(17.)).font_weight(gpui::FontWeight::SEMIBOLD).text_center().child(name))
            .child(div().w_full().flex().flex_col().gap(px(6.))
                .child(row("Size", files::size_text(doc.size)))
                .child(row("Kind", kind))
                .children(at.map(|ms| row("Modified", wheel_webkit::date(ms)))))
    }
}

fn resolve_with(this: &mut Phone, key: &str, answer: &str) {
    if this.files.pages.get_mut(key).and_then(|p| p.doc.as_mut()).is_some_and(|d| d.resolve(answer)) {
        log::info!("wheel-ios: files {key}: conflict answered {answer}");
    }
}

fn page_text_in(editor: &Option<Entity<InputState>>, cx: &Context<Phone>) -> String {
    editor.as_ref().map(|e| e.read(cx).value().to_string()).unwrap_or_default()
}

fn note_line(text: &str) -> gpui::Div {
    div().h(px(ROW)).px(px(ROW_SIDE)).flex().items_center().text_size(px(15.)).text_color(rgb(racks::TEXT_TERTIARY)).child(text.to_owned())
}
