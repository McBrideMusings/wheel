//! A chat's links on the phone, by the Mac's rules (`chat_links`): a reply links the files wheeld
//! finds and the panes that exist; a tap opens a page, a file or an artifact in a pane beside the
//! chat's (a page in Safari with `links.open = os`), shows a pane or a space, runs a command
//! beside the chat, copies, or hands a system address to the phone.
use crate::app::{Phone, Route, key_pane};
use gpui::{ClipboardItem, Context};
use std::collections::HashMap;
use std::rc::Rc;
use wheel_gpui_core::chat_links::{self, Held, Knowledge, Probes, Settings, Target};
use wheel_gpui_core::markdown::{Block, Text};
use wheel_proto::{ClientMsg, ServerMsg};

#[derive(Default)]
pub struct PhoneLinks {
    /// `chat.links.*` and `links.*` as each space resolves them, by `plugin_key(server, space)`.
    settings: HashMap<String, Settings>,
    /// What each server said of the files its chats name.
    probes: HashMap<usize, Probes>,
    /// Moves when what a link shows changed (a file's answer, a pane's chip, a setting), so a
    /// reply's links are made again.
    pub generation: u64,
    /// Every pane's chip the links last read from the layouts.
    chips: Vec<String>,
    /// The generation the chats' rows were last measured at.
    measured: u64,
}

/// Where a link starts: its server, the space and pane beside which things open, and the
/// directory its relative paths start from.
#[derive(Clone, Debug)]
pub struct Place {
    pub server: usize,
    pub space: String,
    pub pane: String,
    pub dir: String,
}

impl Phone {
    /// Where chat `key` (`server/agent`) is: the space and pane holding the agent, and its
    /// directory (the agent's own, else its pane's).
    pub(crate) fn chat_place(&self, key: &str) -> Option<Place> {
        let (server, agent) = key.split_once('/')?;
        let server: usize = server.parse().ok()?;
        let spaces = &self.remotes.get(server)?.layout.spaces;
        let (space, leaf) = spaces.iter().find_map(|s| s.all().find(|l| l.agent.as_deref() == Some(agent)).map(|l| (s, l)))?;
        let footer = self.chats.get(key).and_then(|c| c.transcript.footer.as_ref()).map(|f| f.directory.clone()).filter(|d| !d.is_empty());
        let dir = footer.unwrap_or_else(|| space.pane_dir(&leaf.id).unwrap_or_default().to_owned());
        Some(Place { server, space: space.id.clone(), pane: leaf.id.clone(), dir })
    }

    /// Where pane `pane` of server `server` is, with `dir` as its links' directory.
    pub(crate) fn pane_place(&self, server: usize, pane: &str, dir: String) -> Option<Place> {
        let space = self.remotes.get(server)?.layout.spaces.iter().find(|s| s.all().any(|l| l.id == pane))?;
        Some(Place { server, space: space.id.clone(), pane: pane.to_owned(), dir })
    }

    fn link_settings(&self, server: usize, space: &str) -> Settings {
        self.links.settings.get(&crate::app::plugin_key(server, space)).cloned().unwrap_or_default()
    }

    /// A space's resolved settings: the links' part of them.
    pub(crate) fn link_settings_in(&mut self, server: usize, space: &str, settings: &[wheel_proto::SettingInfo]) {
        let mut read = Settings::default();
        for s in settings.iter().filter(|s| s.key.starts_with("chat.links.") || s.key.starts_with("links.")) {
            read.apply(&s.key, &s.value);
        }
        let key = crate::app::plugin_key(server, space);
        if self.links.settings.get(&key).is_none_or(|old| format!("{old:?}") != format!("{read:?}")) {
            self.links.settings.insert(key, read);
            self.links.generation += 1;
        }
    }

    /// Make `make` with what the phone knows about chat `key`'s links: its space's settings, the
    /// files wheeld found and the panes that exist. With `ask`, a file not asked about is queued.
    fn with_knowledge<R>(&self, key: &str, ask: bool, make: impl FnOnce(&Settings, &Knowledge) -> R) -> Option<R> {
        let place = self.chat_place(key)?;
        let settings = self.link_settings(place.server, &place.space);
        let probes = self.links.probes.get(&place.server)?;
        let file = |path: &str| probes.file(&place.dir, path, ask);
        let spaces = &self.remotes[place.server].layout.spaces;
        let pane = |id: &str| -> Option<(String, chat_links::Target)> {
            if id.starts_with('s') {
                return spaces.iter().find(|s| s.id == id).map(|s| (format!("{id} · {}", s.name), chat_links::Target::Space(id.to_owned())));
            }
            let leaf = spaces.iter().find_map(|s| s.all().find(|l| if id.starts_with('w') { l.mirror.is_none() && l.agent.as_deref() == Some(id) } else { l.id == id }))?;
            Some((format!("{id} · {}", crate::space::pane_name(leaf)), chat_links::Target::Pane(leaf.id.clone())))
        };
        Some(make(&settings, &Knowledge { file: &file, pane: &pane }))
    }

    /// A reply's blocks with their links. While the reply is `streaming`, its last block may end
    /// in half a path, so its files are not asked about until the reply ends.
    pub(crate) fn linked_blocks(&self, key: &str, blocks: &[Block], streaming: bool) -> Vec<Block> {
        let done = if streaming { blocks.len().saturating_sub(1) } else { blocks.len() };
        let Some(mut out) = self.with_knowledge(key, true, |s, k| chat_links::link_blocks(&blocks[..done], s, k, &mut vec![])) else { return blocks.to_vec() };
        out.extend(self.with_knowledge(key, false, |s, k| chat_links::link_blocks(&blocks[done..], s, k, &mut vec![])).unwrap_or_default());
        out
    }

    /// A plain text of chat `key` with its links.
    pub(crate) fn linked_text(&self, key: &str, text: &str) -> Text {
        let plain = Text { text: text.to_owned(), runs: vec![] };
        self.with_knowledge(key, true, |s, k| chat_links::link_text(&plain, s, k, &mut vec![])).unwrap_or(plain)
    }

    /// Each frame: move the generation when a pane's chip changed, and ask each server about the
    /// files the last frame found.
    pub(crate) fn tick_links(&mut self) {
        let mut chips: Vec<String> = self.remotes.iter().enumerate().flat_map(|(n, r)| r.layout.spaces.iter().flat_map(move |s| s.all().map(move |l| format!("{n} {} · {}", l.id, crate::space::pane_name(l))))).collect();
        chips.sort();
        if chips != self.links.chips {
            self.links.chips = chips;
            self.links.generation += 1;
        }
        // A reply whose links changed may take another height.
        if self.links.measured != self.links.generation {
            self.links.measured = self.links.generation;
            for chat in self.chats.values() {
                chat.list.remeasure();
            }
        }
        for server in 0..self.remotes.len() {
            let remote = &self.remotes[server];
            let (up, watching) = (remote.up, remote.offer.as_ref().is_some_and(|o| o.has("file_watch")));
            let mut next = self.next_req;
            let asks = self.links.probes.entry(server).or_default().asks(up, watching, || {
                next += 1;
                next
            });
            self.next_req = next;
            for ask in &asks {
                self.remotes[server].send(ask);
            }
        }
    }

    /// A new connection: every file is asked about again.
    pub(crate) fn links_up(&mut self, server: usize) {
        self.links.probes.entry(server).or_default().reconnected();
    }

    /// wheeld's answers about files. Returns whether `message` was one.
    pub(crate) fn on_links_message(&mut self, server: usize, message: &ServerMsg) -> bool {
        let probes = self.links.probes.entry(server).or_default();
        let answer = match message {
            ServerMsg::FileChanged { path, cwd, resolved, found } => probes.changed(cwd.as_deref().unwrap_or_default(), path, resolved, *found),
            ServerMsg::FilePeek { req, path, found, watched, .. } => match probes.answered(*req, path, *found, *watched) {
                None => return false,
                some => some,
            },
            _ => return false,
        };
        if let Some(((dir, path), moved)) = answer {
            log::info!("wheel-ios: link file {path} in {dir}: {}", if moved { "changed" } else { "same" });
            if moved {
                self.links.generation += 1;
            }
        }
        true
    }

    /// What a tap on a link in chat `key` calls: `open_link` from the chat's place.
    pub(crate) fn link_opener(cx: &mut Context<Self>) -> wheel_views::chat::OpenLink {
        let weak = cx.entity().downgrade();
        Rc::new(move |key, address, _, _, cx| {
            let _ = weak.update(cx, |this, cx| {
                let place = match key.strip_prefix("files:") {
                    Some(files) => this.files_link_place(files),
                    None => this.chat_place(key),
                };
                match place {
                    Some(place) => this.open_link(&place, address, cx),
                    None => log::info!("wheel-ios: link {address} from {key}, which no space holds"),
                }
                cx.notify();
            });
        })
    }

    /// Do what a tap on `address` does from `place`: a phone has no keys held, so `links.open`
    /// alone says where a page goes.
    pub(crate) fn open_link(&mut self, place: &Place, address: &str, cx: &mut Context<Self>) {
        // This build fetches no web images: the placeholder opens the picture's page.
        let address = address.strip_prefix(wheel_views::chat::LOAD_IMAGE).unwrap_or(address);
        let Some(target) = Target::from_address(address) else {
            log::info!("wheel-ios: link {address} is no link");
            return;
        };
        // A run or copy address carries the process's key, which never goes to the log.
        let shown = match &target {
            Target::Run(_) => "run",
            Target::Copy(_) => "copy",
            _ => address,
        };
        let system = self.link_settings(place.server, &place.space).opens_in_os(Held::default());
        let done = match target {
            Target::Web(url) if system => open_outside(&url),
            Target::Web(url) => self.open_beside(place, Some(url), None),
            Target::File { path, .. } => {
                let req = self.req();
                let file = wheel_proto::FilesPath::File(chat_links::in_dir(Some(&place.dir), path));
                self.remotes[place.server].send(&ClientMsg::PaneOpen { req: Some(req), pane: place.pane.clone(), files: Some(file), reuse: true, dir: Some(wheel_proto::Dir::Right), url: None, home: None, artifact: None, scope: None, focus: false, site: None });
                "files beside"
            }
            Target::Artifact(name) => self.open_beside(place, None, Some(name)),
            Target::Pane(id) => self.show_pane(place.server, &id),
            Target::Space(name) => self.show_space(place.server, &name),
            Target::Run(command) => {
                let req = self.req();
                self.remotes[place.server].send(&ClientMsg::PaneRun { req: Some(req), pane: place.pane.clone(), command, focus: false, site: None, exec: false });
                "run beside"
            }
            Target::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                "copied"
            }
            Target::System(url) => open_outside(&url),
        };
        log::info!("wheel-ios: link {shown} from {}: {done}", place.pane);
    }

    fn open_beside(&mut self, place: &Place, url: Option<String>, artifact: Option<String>) -> &'static str {
        let req = self.req();
        self.remotes[place.server].send(&ClientMsg::PaneOpen { req: Some(req), pane: place.pane.clone(), files: None, reuse: false, dir: Some(wheel_proto::Dir::Right), url, home: None, artifact, scope: None, focus: false, site: None });
        "opened beside"
    }

    /// Show pane `id`'s page; a backgrounded pane shows the tray, where it is listed.
    fn show_pane(&mut self, server: usize, id: &str) -> &'static str {
        let spaces = &self.remotes[server].layout.spaces;
        let Some(space) = spaces.iter().find(|s| s.all().any(|l| l.id == id)) else { return "no such pane" };
        let pages = Self::pages(space);
        let page = pages.iter().position(|l| l.id == id).unwrap_or(pages.len());
        self.route = Route::Space { server, space: space.id.clone(), page };
        self.report_view();
        "shown"
    }

    fn show_space(&mut self, server: usize, name: &str) -> &'static str {
        let Some(space) = self.remotes[server].layout.spaces.iter().find(|s| s.id == name || s.name == name).map(|s| s.id.clone()) else { return "no such space" };
        self.route = Route::Space { server, space, page: 0 };
        self.report_view();
        "shown"
    }

    /// A Files pane's Markdown links start from the open file's directory.
    fn files_link_place(&self, key: &str) -> Option<Place> {
        let page = self.files.pages.get(key)?;
        let dir = match page.doc.as_ref().map(|d| wheel_gpui_core::files::parent(&d.path)).filter(|p| !p.is_empty()) {
            Some(parent) => wheel_gpui_core::files::join(&page.folder.root, parent),
            None => page.folder.root.clone(),
        };
        self.pane_place(page.server, key_pane(key), dir)
    }
}

impl Phone {
    /// A link that leaves web page `key`: to the system when its scheme may be.
    pub(crate) fn open_page_link(&self, key: &str, url: &str) {
        let server = crate::web::server_of(key);
        let space = self.remotes.get(server).and_then(|r| r.layout.spaces.iter().find(|s| s.all().any(|l| l.id == key_pane(key))));
        let added = space.map(|s| self.link_settings(server, &s.id).schemes).unwrap_or_default();
        if wheel_chat::links::system_may_open(url, &added) {
            log::info!("wheel-ios: web page {key} opens a link outside");
            crate::web::open_outside(url);
        } else {
            log::info!("wheel-ios: web page {key} refused a link to the system");
        }
    }
}

/// Hand `url` to whatever on the phone opens it (Safari for a web page).
fn open_outside(url: &str) -> &'static str {
    crate::web::open_outside(url);
    "opened outside"
}
