//! The transcript's links (`crate::chat_links`): which settings a chat reads, the files wheeld
//! is asked about, and what a click does. A page or a file opens where `links.open` says (in
//! Wheel: a browser pane beside the chat), the other place with `links.modifier` held; a pane
//! link focuses the pane and an artifact opens beside the chat. A page's own links that leave it
//! (a web pane's or a browser pane's) follow the same rule (`open_page_link`), but open no file.
use super::*;
use super::open_file::{FileAt, How};
use crate::chat_links::{self, Held, Knowledge, Probe, Settings, Target, in_dir};
use serde_json::{Value, json};
use std::cell::Cell;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};

/// What the client knows and is waiting for about the links of every transcript.
#[derive(Default)]
pub struct LinkState {
    /// `chat.links.*` and `links.*` as resolved for each space; `None` is the machine's.
    pub settings: HashMap<Option<String>, Settings>,
    /// Each (space, key) value `settings` was made from, so the same value again changes nothing.
    setting_values: HashMap<(Option<String>, String), String>,
    /// What wheeld said of each file the chats name.
    probes: chat_links::Probes,
    /// Each agent's attach count and the finished tool calls already taken from it
    /// (`Transcript::tools_done`), by call id.
    tools_seen: HashMap<String, (u64, u64, HashSet<String>)>,
    /// Directories where a tool call finished since the last sweep (`SWEEP`).
    dirty: HashSet<String>,
    /// When the last sweep asked again about files answered before.
    swept: Option<std::time::Instant>,
    /// Files asked about and sweeps taken, for `/state` `links`.
    pub(super) asked: u64,
    pub(super) sweeps: u64,
    /// Moves when what a link shows changed (a probe's answer, a pane's chip, an agent's space
    /// or directory, a setting), so a reply's cached links are made again.
    generation: Cell<u64>,
    /// Moves per directory when a file there was answered (a probe, an image), so only the
    /// transcripts whose paths start there are made again.
    dirs: std::cell::RefCell<HashMap<String, u64>>,
    /// What the links last read from the layout: every space's name, every pane's chip and agent,
    /// every agent's space and directory. The generation moves only when it differs.
    read_from_layout: u64,
    /// Replies whose links were made again, and columns measured again from their first row
    /// because the generation moved: counts for `/state` `links`.
    pub(super) relinked: Cell<u64>,
    pub(super) remeasured: Cell<u64>,
    /// A click the last frame resolved to a link: (agent, address, the keys held).
    pub(super) pending: Option<(String, String, Held)>,
    /// The keys held at the last release.
    pub(super) up_keys: Held,
    /// The link under the pointer, or whose card the pointer is in.
    pub(super) hover: Option<Hover>,
    /// Where the pointer last moved to.
    pub(super) pointer: Option<Point<Pixels>>,
    /// Cards drawn over a hovered link, and frames that had a hover but found no place for its
    /// card: counts for `/state` `link_cards`.
    pub(super) cards: Cell<(u64, u64)>,
    /// What the last click on a link did, for `/state`.
    pub last: Option<Value>,
    /// What the link menu's last item did, for `/state` `link_menu`.
    pub menu_last: Option<Value>,
}
/// A transcript link the pointer is over: the text it is in and its byte range there.
#[derive(Clone, Debug, PartialEq)]
pub struct Hover {
    pub agent: String,
    pub row: usize,
    pub block: usize,
    pub range: std::ops::Range<usize>,
    pub address: String,
}

/// The card over a hovered link: its width, the padding round it and the height of its rows.
pub(super) const CARD_W: f32 = 340.;
const CARD_PAD: f32 = 6.;
const CARD_LINE: f32 = 18.;
pub(super) const CARD_BUTTON_H: f32 = 22.;
const CARD_GAP: f32 = 4.;

/// The keys of `m` as a link click reads them.
pub(super) fn held(m: &gpui::Modifiers) -> Held {
    Held { command: m.platform, shift: m.shift, option: m.alt, control: m.control }
}

/// The layout pane a plugin page's link opens beside: the page's own. None for a view, which draws in no pane.
pub(super) fn link_pane(page: &str) -> Option<&str> {
    wheel_proto::parse_view_address(page).is_none().then_some(page)
}

impl LinkState {
    /// A new connection: wheeld watches nothing for it and answers nothing asked on the last, so
    /// every answered file is asked about again.
    pub(super) fn reconnected(&mut self) {
        self.probes.reconnected();
    }
    pub fn generation(&self) -> u64 {
        self.generation.get()
    }
    /// What the links of a transcript whose paths start in `dir` were made from: the window's
    /// generation and `dir`'s.
    pub fn generation_in(&self, dir: &str) -> (u64, u64) {
        (self.generation.get(), self.dirs.borrow().get(dir).copied().unwrap_or(0))
    }
    pub fn moved(&self) {
        self.generation.set(self.generation.get() + 1);
    }
    /// A file in `dir` was answered: only the transcripts reading paths from `dir` change.
    pub fn moved_in(&self, dir: &str) {
        *self.dirs.borrow_mut().entry(dir.to_owned()).or_default() += 1;
    }
    /// Files asked about whose answers have not come.
    pub fn waiting(&self) -> usize {
        self.probes.waiting()
    }
}

impl Client {
    /// Where agent `agent`'s pane is: its space, its pane id, and the directory its relative
    /// paths start from (the agent's own, else the space's).
    pub(super) fn agent_place(&self, agent: &str) -> Option<(String, String, String)> {
        let (space, leaf) = self.spaces.iter().find_map(|s| s.all().find(|l| l.agent.as_deref() == Some(agent)).map(|l| (s, l)))?;
        let dir = self.transcripts.get(agent).and_then(|t| t.footer.as_ref()).map(|f| f.directory.clone()).filter(|d| !d.is_empty()).unwrap_or_else(|| space.pane_dir(&leaf.id).unwrap_or_default().to_owned());
        Some((space.id.clone(), leaf.id.clone(), dir))
    }
    fn link_settings(&self, space: Option<&str>) -> Settings {
        self.links.settings.get(&space.map(str::to_owned)).or_else(|| self.links.settings.get(&None)).cloned().unwrap_or_default()
    }
    /// Take one resolved setting for `space`.
    pub(super) fn link_setting(&mut self, space: Option<&str>, key: &str, value: &str) {
        if key.starts_with("chat.links.") || key.starts_with("links.") {
            // What `space` read for `key` before: its own value, else the machine's. A space's
            // settings come each time it is first shown, mostly the values it already reads.
            let values = &mut self.links.setting_values;
            let before = values.get(&(space.map(str::to_owned), key.to_owned())).or_else(|| values.get(&(None, key.to_owned()))).cloned();
            values.insert((space.map(str::to_owned), key.to_owned()), value.to_owned());
            let base = self.link_settings(space);
            self.links.settings.entry(space.map(str::to_owned)).or_insert(base).apply(key, value);
            if before.as_deref() != Some(value) {
                self.links.moved();
            }
        }
    }
    /// The chip and target for a pane id (`p1958 · Claude`), a space id or an agent id, which
    /// opens its pane; none when no space holds it.
    fn pane_chip(&self, id: &str) -> Option<(String, Target)> {
        if id.starts_with('s') {
            return self.spaces.iter().find(|s| s.id == id).map(|s| (format!("{id} · {}", s.name), Target::Space(id.to_owned())));
        }
        let leaf = self.spaces.iter().find_map(|s| s.all().find(|l| if id.starts_with('w') { l.mirror.is_none() && l.agent.as_deref() == Some(id) } else { l.id == id }))?;
        Some((format!("{id} · {}", self.pane_label(leaf)), Target::Pane(leaf.id.clone())))
    }
    /// Run `make` with what the client knows about `agent`'s chat: its settings and the files and
    /// panes a text names. With `ask`, a file not asked about yet is queued for wheeld.
    fn with_knowledge<R>(&self, agent: &str, ask: bool, make: impl FnOnce(&Settings, &Knowledge) -> R) -> R {
        let place = self.agent_place(agent);
        let settings = self.link_settings(place.as_ref().map(|p| p.0.as_str()));
        let dir = place.map(|p| p.2).unwrap_or_default();
        let file = |path: &str| self.links.probes.file(&dir, path, ask);
        let pane = |id: &str| self.pane_chip(id);
        make(&settings, &Knowledge { file: &file, pane: &pane })
    }
    /// A plain text of `agent`'s transcript with its links.
    pub(super) fn linked_text(&self, agent: &str, text: &str) -> Text {
        let plain = Text { text: text.to_owned(), runs: vec![] };
        self.with_knowledge(agent, true, |s, k| chat_links::link_text(&plain, s, k, &mut vec![]))
    }
    /// A reply's blocks with their links. While the reply `streaming`, its last block may end in
    /// half a path, so its files are not asked about until the reply ends.
    pub(super) fn linked_blocks(&self, agent: &str, blocks: &[Block], streaming: bool) -> Vec<Block> {
        self.links.relinked.set(self.links.relinked.get() + 1);
        let done = if streaming { blocks.len().saturating_sub(1) } else { blocks.len() };
        let mut out = self.with_knowledge(agent, true, |s, k| chat_links::link_blocks(&blocks[..done], s, k, &mut vec![]));
        out.extend(self.with_knowledge(agent, false, |s, k| chat_links::link_blocks(&blocks[done..], s, k, &mut vec![])));
        out
    }
    /// Move the generation when what links read from the layout changed: a space's name, a pane's
    /// chip or agent, or an agent's space or directory.
    fn read_layout(&mut self) {
        // Runs every frame: one hash, summed so neither pane nor map order counts.
        let one = |value: &dyn Fn(&mut DefaultHasher)| {
            let mut h = DefaultHasher::new();
            value(&mut h);
            h.finish()
        };
        let mut read = 0u64;
        for s in &self.spaces {
            read = read.wrapping_add(one(&|h| (&s.id, &s.name).hash(h)));
            for l in s.all() {
                read = read.wrapping_add(one(&|h| (&l.id, &l.agent, Self::pane_label_source(l)).hash(h)));
                // Where an agent's paths resolve (`agent_place`).
                let Some((agent, t)) = l.agent.as_ref().and_then(|a| Some((a, self.transcripts.get(a)?))) else { continue };
                let dir = t.footer.as_ref().map(|f| f.directory.as_str()).filter(|d| !d.is_empty()).or_else(|| s.pane_dir(&l.id));
                read = read.wrapping_add(one(&|h| (agent, &s.id, dir).hash(h)));
            }
        }
        if read != self.links.read_from_layout {
            self.links.read_from_layout = read;
            self.links.moved();
        }
    }
    /// Ask wheeld about the files the last frame found. A tool call that finished (it may have
    /// made or removed a file) asks again about the answered files its row names. A file that was
    /// found is mostly watched by wheeld, which says when it changes; every `SWEEP`, each found
    /// file it does not watch and each missing file of a directory where a tool call finished since
    /// the last sweep is asked about again, and each answer stays until the new one comes.
    pub(super) fn ask_probes(&mut self) {
        const SWEEP: std::time::Duration = std::time::Duration::from_secs(60);
        self.read_layout();
        let mut again: HashSet<(String, String)> = HashSet::new();
        let agents: Vec<String> = self.transcripts.keys().cloned().collect();
        for agent in agents {
            let Some((space, _, dir)) = self.agent_place(&agent) else { continue };
            let t = &self.transcripts[&agent];
            let (attaches, events, seen) = self.links.tools_seen.entry(agent.clone()).or_default();
            if (*attaches, *events) == (t.attaches, t.tool_events) {
                continue;
            }
            *events = t.tool_events;
            // The calls an attach brought are history: taken without asking. A re-attach marks the
            // directory, as calls may have finished while the client was away.
            if *attaches != t.attaches {
                if *attaches > 0 {
                    self.links.dirty.insert(dir.clone());
                }
                *attaches = t.attaches;
                *seen = t.tools_done().map(|(id, _)| id.to_owned()).collect();
                continue;
            }
            let fresh: Vec<String> = t.tools_done().filter_map(|(id, text)| (!seen.contains(id)).then(|| { seen.insert(id.to_owned()); text() })).collect();
            if fresh.is_empty() {
                continue;
            }
            self.links.dirty.insert(dir.clone());
            let settings = self.link_settings(Some(&space));
            let (unknown, no_pane) = (|_: &str| Probe::Unknown, |_: &str| None);
            for text in fresh {
                let mut files = vec![];
                chat_links::link_text(&Text { text, runs: vec![] }, &settings, &Knowledge { file: &unknown, pane: &no_pane }, &mut files);
                again.extend(files.into_iter().map(|path| (dir.clone(), path)));
            }
        }
        let now = std::time::Instant::now();
        let sweep = match self.links.swept {
            Some(at) => now.duration_since(at) >= SWEEP,
            None => {
                self.links.swept = Some(now);
                false
            }
        };
        if sweep {
            self.links.swept = Some(now);
            self.links.sweeps += 1;
            let dirty = std::mem::take(&mut self.links.dirty);
            again.extend(self.links.probes.due(&dirty));
        }
        self.links.probes.again(again);
        let (up, watching) = (self.link == Link::Up, self.server_has("file_watch"));
        let mut next = self.next_req;
        let asks = self.links.probes.asks(up, watching, || {
            next += 1;
            next - 1
        });
        self.next_req = next;
        self.links.asked += asks.len() as u64;
        for ask in &asks {
            self.send(ask);
        }
    }
    /// wheeld's word that a file it watches changed.
    pub(super) fn on_file_changed(&mut self, dir: &str, path: &str, resolved: &str, found: bool) {
        let answer = self.links.probes.changed(dir, path, resolved, found);
        self.answer_probe(answer, resolved, found);
    }
    /// A file's answer: its directory's links are made again when what it shows changed (the
    /// same answer again, a re-ask after a row, changes nothing).
    fn answer_probe(&mut self, answer: Option<(chat_links::FileKey, bool)>, resolved: &str, found: bool) -> bool {
        let Some(((dir, path), moved)) = answer else { return false };
        self.log_local(format!("link file {path} in {dir}: {}", if found { resolved } else { "missing" }));
        if moved {
            self.links.moved_in(&dir);
        }
        true
    }
    /// wheeld's answer about a file. Returns whether the answer was one of these.
    pub(super) fn on_file_probe(&mut self, req: u64, resolved: &str, found: bool, watched: bool) -> bool {
        let answer = self.links.probes.answered(req, resolved, found, watched);
        self.answer_probe(answer, resolved, found)
    }
    /// The link address under `point` in `agent`'s transcript, from the last frame's texts.
    pub(super) fn link_at(&self, agent: &str, point: Point<Pixels>) -> Option<String> {
        let drawn = self.drawn.borrow();
        let d = drawn.iter().find(|d| d.agent == agent && !d.links.is_empty() && d.layout.bounds().contains(&point))?;
        let at = d.layout.index_for_position(point).ok()?;
        d.links.iter().find(|(r, _)| r.contains(&at)).map(|(_, a)| a.clone())
    }
    /// The transcript link under `point`, from the last frame's texts.
    fn link_under(&self, point: Point<Pixels>) -> Option<Hover> {
        let drawn = self.drawn.borrow();
        drawn.iter().filter(|d| !d.links.is_empty() && d.layout.bounds().contains(&point)).find_map(|d| {
            let at = d.layout.index_for_position(point).ok()?;
            let (range, address) = d.links.iter().find(|(r, _)| r.contains(&at))?;
            Some(Hover { agent: d.agent.clone(), row: d.row, block: d.block, range: range.clone(), address: address.clone() })
        })
    }
    /// The card's place for `hover` in the last frame: above the line the link starts on (below it
    /// when the window's top would cut it), inside the text's column. None when the link's text is not drawn.
    pub(super) fn card_rect(&self, hover: &Hover) -> Option<Bounds<Pixels>> {
        let drawn = self.drawn.borrow();
        let d = drawn.iter().find(|d| d.agent == hover.agent && d.row == hover.row && d.block == hover.block && d.links.iter().any(|(r, _)| *r == hover.range))?;
        let at = d.layout.position_for_index(hover.range.start)?;
        let height = px(card_height(&hover.address));
        let y = if at.y >= height { at.y - height } else { at.y + d.layout.line_height() };
        // Kept inside the text's own column, so it never runs over the pane beside it.
        let text = d.layout.bounds();
        let x = at.x.min(text.right() - px(CARD_W)).max(text.left());
        Some(Bounds { origin: gpui::point(x, y), size: gpui::size(px(CARD_W), height) })
    }
    /// What the pointer at `point` hovers: the link under it, else the hovered link whose card it
    /// is in, so the pointer can move from a link onto its card's buttons.
    pub(super) fn hover_at(&self, point: Point<Pixels>) -> Option<Hover> {
        // The card lies over the transcript: a link under it never takes the hover from it.
        self.links.hover.clone().filter(|h| self.card_rect(h).is_some_and(|r| r.contains(&point))).or_else(|| self.link_under(point))
    }
    /// The card over the hovered link: what it opens in full, and for a file the Reveal in Finder
    /// and Open buttons. It lies over the transcript and moves nothing.
    pub(super) fn link_card(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let hover = self.links.hover.clone()?;
        let (drawn, lost) = self.links.cards.get();
        let Some(rect) = self.card_rect(&hover) else {
            self.links.cards.set((drawn, lost + 1));
            return None;
        };
        self.links.cards.set((drawn + 1, lost));
        let line = div().h(px(CARD_LINE)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_xs().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(card_text(&hover.address));
        let mut card = div().id("link-card").occlude().absolute().left(rect.origin.x).top(rect.origin.y).w(rect.size.width).h(rect.size.height)
            .p(px(CARD_PAD)).flex().flex_col().gap(px(CARD_GAP)).rounded_md().bg(rgb(crate::racks::SURFACE_CARD)).border_1().border_color(rgb(crate::racks::LINE_HAIRLINE))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(line);
        if matches!(Target::from_address(&hover.address), Some(Target::File { .. })) {
            let mut buttons = div().flex().gap(px(CARD_GAP));
            for (id, label, width, reveal) in self.card_buttons() {
                let (agent, address) = (hover.agent.clone(), hover.address.clone());
                buttons = buttons.child(div().id(id).flex_none().w(px(width)).h(px(CARD_BUTTON_H)).flex().items_center().justify_center().rounded_sm()
                    .bg(rgb(crate::racks::SURFACE_CONTROL)).hover(|s| s.bg(rgb(crate::racks::LINE_HAIRLINE))).cursor_pointer().text_xs().child(label)
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.file_card_action(&agent, &address, reveal, cx);
                        cx.notify();
                    })));
            }
            card = card.child(buttons);
        }
        Some(card.into_any_element())
    }
    /// A file card's buttons: id, label, width and whether it reveals. Finder cannot show a file
    /// on another machine.
    pub(super) fn card_buttons(&self) -> Vec<(&'static str, &'static str, f32, bool)> {
        let reveal = (!self.daemon_is_remote()).then_some(("link-card-reveal", "Reveal in Finder", 120., true));
        reveal.into_iter().chain([("link-card-open", "Open", 64., false)]).collect()
    }
    /// Do what a click on `address` in `agent`'s chat does with `keys` held.
    /// What a press on a transcript picture calls: `open_link` on this client.
    pub(super) fn link_opener(cx: &mut Context<Self>) -> wheel_views::chat::OpenLink {
        let weak = cx.entity().downgrade();
        std::rc::Rc::new(move |agent, address, keys, _, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.open_link(agent, address, keys, cx);
                cx.notify();
            });
        })
    }

    pub(super) fn open_link(&mut self, agent: &str, address: &str, keys: Held, cx: &mut Context<Self>) {
        // A task box or a lettered option fills the composer; nothing is sent.
        if let Some(line) = wheel_chat::marks::mark_line(address.to_owned()) {
            let draft = self.drafts.get(&self.keys.of(agent)).cloned().unwrap_or_default();
            self.set_draft(agent, wheel_chat::marks::toggle_mark(draft, line));
            return;
        }
        if let Some(url) = address.strip_prefix(wheel_views::chat::LOAD_IMAGE) {
            // The row's kept texts hold the placeholder's words; the picture's source takes their place.
            self.row_texts.get_mut().remove(agent);
            let dir = self.agent_place(agent).map(|p| p.2).unwrap_or_default();
            self.images.fetch_web(&dir, url);
            // The row draws "Loading" now and grows again when the picture comes.
            self.links.moved_in(&dir);
            self.log(format!("loading web image {url} for {agent}"));
            cx.notify();
            return;
        }
        let Some(target) = Target::from_address(address) else {
            self.log_local(format!("link from {agent}: {address} is no link"));
            return;
        };
        let place = self.agent_place(agent);
        let settings = self.link_settings(place.as_ref().map(|p| p.0.as_str()));
        // A run or copy address carries the process's key, which never goes to the log.
        let shown = match &target { Target::Run(_) => "run".to_owned(), Target::Copy(_) => "copy".to_owned(), _ => address.to_owned() };
        let system = settings.opens_in_os(keys);
        let mut record = json!({"agent": agent, "address": shown, "keys": keys, "os": system});
        // A page or a file the system opens; a hidden check app records it and opens nothing.
        let system_open = |this: &mut Self, url: String, record: &mut Value, cx: &mut Context<Self>| {
            record["opened"] = json!("system");
            record["url"] = json!(url);
            if this.hidden {
                record["skipped"] = json!(true);
            } else {
                cx.open_url(&url);
            }
        };
        let beside = |this: &mut Self, url: Option<String>, artifact: Option<String>, record: &mut Value| {
            let Some((_, pane, _)) = this.agent_place(agent) else { return };
            record["opened"] = json!("pane");
            record["beside"] = json!(pane);
            record["url"] = json!(url);
            record["artifact"] = json!(artifact);
            this.send_layout(|req| ClientMsg::PaneOpen { req: Some(req), pane, files: None, reuse: false, dir: Some(wheel_proto::Dir::Right), url, home: None, artifact, scope: None, focus: false, site: None });
        };
        match target {
            Target::Web(url) => {
                if system {
                    system_open(self, url, &mut record, cx);
                } else {
                    beside(self, Some(url), None, &mut record);
                }
            }
            Target::File { path, line } => {
                let path = in_dir(place.as_ref().map(|p| p.2.as_str()), path);
                if system {
                    self.open_wheeld_file(FileAt::Path(path), How::Default, &mut record, cx);
                } else if let Some((_, pane, _)) = place {
                    record["opened"] = json!("files");
                    record["beside"] = json!(pane);
                    record["path"] = json!(path);
                    record["line"] = json!(line);
                    let file = wheel_proto::FilesPath::File(path.clone());
                    let req = self.send_layout_req(|req| ClientMsg::PaneOpen { req: Some(req), pane, files: Some(file), reuse: true, dir: Some(wheel_proto::Dir::Right), url: None, home: None, artifact: None, scope: None, focus: false, site: None });
                    if let Some(line) = line {
                        self.files.opening.insert(req, line);
                    }
                }
            }
            Target::Pane(id) => {
                record["opened"] = json!("focus");
                record["pane"] = json!(id);
                if self.spaces.iter().any(|s| s.all().any(|l| l.id == id)) {
                    self.show_pane(&id);
                } else {
                    record["missing"] = json!(true);
                }
            }
            Target::Space(name) => {
                record["opened"] = json!("space");
                match self.spaces.iter().find(|s| s.id == name || s.name == name).map(|s| s.id.clone()) {
                    Some(id) => {
                        record["space"] = json!(id);
                        self.show_space_anywhere(&id);
                    }
                    None => record["missing"] = json!(true),
                }
            }
            Target::Artifact(name) => beside(self, None, Some(name), &mut record),
            Target::Run(command) => {
                if let Some((_, pane, _)) = place {
                    record["opened"] = json!("run");
                    self.send_layout(|req| ClientMsg::PaneRun { req: Some(req), pane, command, focus: false, site: None, exec: false });
                }
            }
            Target::Copy(text) => {
                record["opened"] = json!("copy");
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            Target::System(url) => system_open(self, url, &mut record, cx),
        }
        self.log_local(format!("link from {agent}: {record}"));
        self.links.last = Some(record);
    }
    /// A file card's button on `address` in `agent`'s chat: Reveal in Finder selects the file in
    /// Finder, Open opens it with its default app (an app or a script is revealed instead, as
    /// opening runs it).
    pub(super) fn file_card_action(&mut self, agent: &str, address: &str, reveal: bool, cx: &mut Context<Self>) {
        let Some(Target::File { path, .. }) = Target::from_address(address) else { return };
        let path = in_dir(self.agent_place(agent).as_ref().map(|p| p.2.as_str()), path);
        let mut record = json!({"agent": agent, "address": address, "card": true});
        self.open_wheeld_file(FileAt::Path(path), if reveal { How::Reveal } else { How::Default }, &mut record, cx);
        self.log_local(format!("link card from {agent}: {record}"));
        self.links.last = Some(record);
    }
    /// Hand `url`, a link of a page no pane holds, to the system when its scheme may be.
    pub(super) fn open_unplaced_link(&mut self, url: &str, cx: &mut Context<Self>) {
        if !wheel_chat::links::system_may_open(url, &self.link_settings(None).schemes) {
            self.log(format!("refused a link to the system: {url}"));
        } else if !self.hidden {
            cx.open_url(url);
        }
    }
    /// A link that leaves pane `pane`'s page (`BrowserEvent::Link`), clicked with `keys` held: it
    /// opens where `links.open` says. In Wheel, a browser pane goes to it itself and a web pane
    /// opens it in a browser pane beside it; an address that is no web page goes to the system
    /// when `system_may_open` its scheme, and is refused otherwise. `files` lets a file address
    /// open the file: only for a link Wheel or a plugin wrote, never a web page's.
    pub(super) fn open_page_link(&mut self, pane: &str, url: &str, keys: Held, files: bool, cx: &mut Context<Self>) {
        let Some((space, kind)) = self.spaces.iter().find_map(|s| s.all().find(|l| l.id == pane).map(|l| (s.id.clone(), l.kind.clone()))) else {
            self.log_local(format!("page link from {pane}, which no space holds: {url}"));
            return;
        };
        let settings = self.link_settings(Some(&space));
        let web = matches!(Target::from_address(url), Some(Target::Web(_)));
        let os = !web || settings.opens_in_os(keys);
        let mut record = json!({"pane": pane, "url": url, "keys": keys, "os": os});
        if os {
            if files && let Some(Target::File { path, .. }) = Target::from_address(url) {
                self.open_wheeld_file(FileAt::Path(path), How::Default, &mut record, cx);
            } else if wheel_chat::links::system_may_open(url, &settings.schemes) {
                record["opened"] = json!("system");
                if self.hidden {
                    record["skipped"] = json!(true);
                } else {
                    cx.open_url(url);
                }
            } else {
                record["opened"] = json!("refused");
            }
        } else if kind == "browser" {
            record["opened"] = json!("here");
            self.native.browser(pane, "opened", json!({"url": url}));
        } else {
            record["opened"] = json!("pane");
            record["beside"] = json!(pane);
            let (pane, url) = (pane.to_owned(), url.to_owned());
            self.send_layout(|req| ClientMsg::PaneOpen { req: Some(req), pane, files: None, reuse: false, dir: Some(wheel_proto::Dir::Right), url: Some(url), home: None, artifact: None, scope: None, focus: false, site: None });
        }
        self.log_local(format!("page link from {pane}: {record}"));
        self.links.last = Some(record);
    }
}

/// `path` made absolute from `dir` when it is relative.
/// The height of the card over a link to `address`: its address line, and a file's buttons.
pub(super) fn card_height(address: &str) -> f32 {
    let file = matches!(Target::from_address(address), Some(Target::File { .. }));
    CARD_PAD * 2. + CARD_LINE + if file { CARD_GAP + CARD_BUTTON_H } else { 0. }
}

/// What a link's card says it opens: a file's path and line, a command a run link runs, and
/// otherwise the address. A run or copy address's key is never shown.
pub(super) fn card_text(address: &str) -> String {
    match Target::from_address(address) {
        Some(Target::File { path, line }) => line.map_or(path.clone(), |l| format!("{path}:{l}")),
        Some(Target::Run(command)) => format!("Run: {command}"),
        Some(Target::Copy(_)) => "Copy to the clipboard".to_owned(),
        Some(Target::Pane(id)) => format!("Pane {id}"),
        Some(Target::Space(name)) => format!("Space {name}"),
        Some(Target::Artifact(name)) => format!("Artifact {name}"),
        _ => address.strip_prefix(wheel_views::chat::LOAD_IMAGE).unwrap_or(address).to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{LinkState, link_pane};

    #[test]
    fn a_plugin_link_opens_beside_the_pane_the_page_draws_in() {
        assert_eq!(link_pane("p12"), Some("p12"));
        assert_eq!(link_pane("view:s1/work/prs"), None);
    }

    #[test]
    fn an_answer_moves_only_its_directory() {
        let links = LinkState::default();
        let (a, b) = (links.generation_in("/a"), links.generation_in("/b"));
        links.moved_in("/a");
        assert_ne!(links.generation_in("/a"), a);
        assert_eq!(links.generation_in("/b"), b);
        let b = links.generation_in("/b");
        links.moved();
        assert_ne!(links.generation_in("/b"), b, "a window-wide change moves every directory");
    }
}
