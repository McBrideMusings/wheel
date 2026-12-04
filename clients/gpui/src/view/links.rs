//! The transcript's links (`crate::chat_links`): which settings a chat reads, the files wheeld
//! is asked about, and what a click does. A page or a file opens where `links.open` says (in
//! Wheel: a browser pane beside the chat), the other place with `links.modifier` held; a pane
//! link focuses the pane and an artifact opens beside the chat. A page's own links that leave it
//! (a web pane's or a browser pane's) follow the same rule (`open_page_link`).
use super::*;
use crate::chat_links::{self, Held, Knowledge, Probe, Settings, Target};
use serde_json::{Value, json};
use std::cell::Cell;

/// What the client knows and is waiting for about the links of every transcript.
#[derive(Default)]
pub struct LinkState {
    /// `chat.links.*` and `links.*` as resolved for each space; `None` is the machine's.
    pub settings: HashMap<Option<String>, Settings>,
    /// Each (space, key) value `settings` was made from, so the same value again changes nothing.
    setting_values: HashMap<(Option<String>, String), String>,
    /// Each (directory, path) asked about, and the answer.
    probes: RefCell<HashMap<(String, String), Probe>>,
    /// Files a frame found that wheeld has not been asked about yet.
    asks: RefCell<Vec<(String, String)>>,
    reqs: HashMap<u64, (String, String)>,
    /// Each agent's attach count and the finished tool calls already taken from it
    /// (`Transcript::tools_done`), by call id.
    tools_seen: HashMap<String, (u64, HashSet<String>)>,
    /// Files found that wheeld does not watch (it has no `file_watch`, or could not watch the
    /// folder): each sweep asks about them again.
    unwatched: HashSet<(String, String)>,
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
    /// What the links last read from the layout: every pane's chip, every agent's space and
    /// directory. The generation moves only when it differs.
    read_from_layout: Vec<String>,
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

impl LinkState {
    fn note_watch(&mut self, key: &(String, String), found: bool, watched: bool) {
        match found && !watched {
            true => self.unwatched.insert(key.clone()),
            false => self.unwatched.remove(key),
        };
    }
    /// What a sweep asks about again: the found files nothing watches, and the missing files of
    /// the directories in `dirty`.
    fn due(&self, dirty: &HashSet<String>) -> Vec<(String, String)> {
        let probes = self.probes.borrow();
        let missing = probes.iter().filter(|((d, _), p)| matches!(p, Probe::Missing) && dirty.contains(d)).map(|(k, _)| k);
        missing.chain(&self.unwatched).cloned().collect()
    }
    /// A new connection: wheeld watches nothing for it and answers nothing asked on the last, so
    /// every answered file is asked about again.
    pub(super) fn reconnected(&mut self) {
        self.reqs.clear();
        let known: Vec<(String, String)> = self.probes.borrow().keys().cloned().collect();
        self.asks.borrow_mut().extend(known);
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
        self.reqs.len()
    }
}

impl Client {
    /// Where agent `agent`'s pane is: its space, its pane id, and the directory its relative
    /// paths start from (the agent's own, else the space's).
    pub(super) fn agent_place(&self, agent: &str) -> Option<(String, String, String)> {
        let (space, leaf) = self.spaces.iter().find_map(|s| s.all().find(|l| l.agent.as_deref() == Some(agent)).map(|l| (s, l)))?;
        let dir = self.transcripts.get(agent).and_then(|t| t.footer.as_ref()).map(|f| f.directory.clone()).filter(|d| !d.is_empty()).unwrap_or_else(|| space.cwd.clone());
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
    /// The chip for pane `id`: `p1958 · Claude`; none when no space holds it.
    fn pane_chip(&self, id: &str) -> Option<String> {
        self.spaces.iter().find_map(|s| s.all().find(|l| l.id == id)).map(|l| format!("{id} · {}", self.pane_label(l)))
    }
    /// Run `make` with what the client knows about `agent`'s chat: its settings and the files and
    /// panes a text names. With `ask`, a file not asked about yet is queued for wheeld.
    fn with_knowledge<R>(&self, agent: &str, ask: bool, make: impl FnOnce(&Settings, &Knowledge) -> R) -> R {
        let place = self.agent_place(agent);
        let settings = self.link_settings(place.as_ref().map(|p| p.0.as_str()));
        let dir = place.map(|p| p.2).unwrap_or_default();
        let file = |path: &str| {
            let key = (dir.clone(), path.to_owned());
            if let Some(p) = self.links.probes.borrow().get(&key) {
                return p.clone();
            }
            if !ask {
                return Probe::Unknown;
            }
            self.links.probes.borrow_mut().insert(key.clone(), Probe::Unknown);
            self.links.asks.borrow_mut().push(key);
            Probe::Unknown
        };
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
    /// Move the generation when what links read from the layout changed: a pane's chip, or an
    /// agent's space or directory.
    fn read_layout(&mut self) {
        let mut read: Vec<String> = self.spaces.iter().flat_map(|s| s.all().map(|l| format!("{} · {}", l.id, self.pane_label(l)))).collect();
        read.extend(self.transcripts.keys().filter_map(|agent| self.agent_place(agent).map(|(space, _, dir)| format!("{agent} {space} {dir}"))));
        read.sort();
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
            let (attaches, seen) = self.links.tools_seen.entry(agent.clone()).or_default();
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
            again.extend(self.links.due(&dirty));
        }
        let waiting: HashSet<(String, String)> = self.links.reqs.values().cloned().collect();
        let answered = |k: &(String, String)| self.links.probes.borrow().get(k).is_some_and(|p| *p != Probe::Unknown);
        let again: Vec<(String, String)> = again.into_iter().filter(|k| answered(k) && !waiting.contains(k)).collect();
        self.links.asks.borrow_mut().extend(again);
        let asks: Vec<(String, String)> = self.links.asks.borrow_mut().drain(..).collect();
        if asks.is_empty() || self.link != Link::Up {
            // Unasked, they are asked again once the link is up; a file answered before keeps its answer.
            self.links.probes.borrow_mut().retain(|key, p| *p != Probe::Unknown || !asks.contains(key));
            return;
        }
        self.links.asked += asks.len() as u64;
        let watching = self.server_has("file_watch");
        for (dir, path) in asks {
            let req = self.req();
            self.links.reqs.insert(req, (dir.clone(), path.clone()));
            let cwd = (!dir.is_empty()).then_some(dir);
            self.send(&match watching {
                true => ClientMsg::FileWatch { req: Some(req), path, cwd },
                false => ClientMsg::FilePeek { req: Some(req), path, cwd, line: None, context: Some(0) },
            });
        }
    }
    /// wheeld's word that a file it watches changed.
    pub(super) fn on_file_changed(&mut self, dir: &str, path: &str, resolved: &str, found: bool) {
        let key = (dir.to_owned(), path.to_owned());
        if self.links.probes.borrow().contains_key(&key) {
            self.answer_probe(key, resolved, found);
        }
    }
    fn answer_probe(&mut self, key: (String, String), resolved: &str, found: bool) {
        self.log(format!("link file {} in {}: {}", key.1, key.0, if found { resolved } else { "missing" }));
        let answer = if found { Probe::Found(resolved.to_owned()) } else { Probe::Missing };
        // The same answer again (a re-ask after a row) changes nothing a link shows.
        if self.links.probes.borrow_mut().insert(key.clone(), answer.clone()).as_ref() != Some(&answer) {
            self.links.moved_in(&key.0);
        }
    }
    /// wheeld's answer about a file. Returns whether the answer was one of these.
    pub(super) fn on_file_probe(&mut self, req: u64, resolved: &str, found: bool, watched: bool) -> bool {
        let Some(key) = self.links.reqs.remove(&req) else { return false };
        self.links.note_watch(&key, found, watched);
        self.answer_probe(key, resolved, found);
        true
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
            for (id, label, width, reveal) in [("link-card-reveal", "Reveal in Finder", 120., true), ("link-card-open", "Open", 64., false)] {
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
    /// Do what a click on `address` in `agent`'s chat does with `keys` held.
    pub(super) fn open_link(&mut self, agent: &str, address: &str, keys: Held, cx: &mut Context<Self>) {
        let Some(target) = Target::from_address(address) else {
            self.log(format!("link from {agent}: {address} is no link"));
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
            this.send_layout(|req| ClientMsg::PaneOpen { req: Some(req), pane, dir: Some(wheel_proto::Dir::Right), url, home: None, artifact, scope: None, focus: false, site: None });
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
                if system && chat_links::runs_when_opened(&path) {
                    // Opening an app or a script runs it: Finder shows it instead.
                    record["opened"] = json!("reveal");
                    record["url"] = json!(path);
                    if !self.hidden {
                        cx.reveal_path(std::path::Path::new(&chat_links::expand_home(&path)));
                    }
                } else if system {
                    system_open(self, chat_links::file_url(&path, None), &mut record, cx);
                } else {
                    beside(self, Some(chat_links::file_url(&path, line)), None, &mut record);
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
                    self.send_layout(|req| ClientMsg::PaneRun { req: Some(req), pane, command, focus: false, site: None });
                }
            }
            Target::Copy(text) => {
                record["opened"] = json!("copy");
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            Target::System(url) => system_open(self, url, &mut record, cx),
        }
        self.log(format!("link from {agent}: {record}"));
        self.links.last = Some(record);
    }
    /// A file card's button on `address` in `agent`'s chat: Reveal in Finder selects the file in
    /// Finder, Open opens it with its default app (an app or a script is revealed instead, as
    /// opening runs it).
    pub(super) fn file_card_action(&mut self, agent: &str, address: &str, reveal: bool, cx: &mut Context<Self>) {
        let Some(Target::File { path, .. }) = Target::from_address(address) else { return };
        let path = in_dir(self.agent_place(agent).as_ref().map(|p| p.2.as_str()), path);
        let reveal = reveal || chat_links::runs_when_opened(&path);
        let mut record = json!({"agent": agent, "address": address, "card": true, "opened": if reveal { "reveal" } else { "system" }});
        if reveal {
            record["url"] = json!(path);
        } else {
            record["url"] = json!(chat_links::file_url(&path, None));
        }
        if self.hidden {
            record["skipped"] = json!(true);
        } else if reveal {
            cx.reveal_path(std::path::Path::new(&chat_links::expand_home(&path)));
        } else {
            cx.open_url(&chat_links::file_url(&path, None));
        }
        self.log(format!("link card from {agent}: {record}"));
        self.links.last = Some(record);
    }
    /// A link that leaves pane `pane`'s page (`BrowserEvent::Link`), clicked with `keys` held: it
    /// opens where `links.open` says. In Wheel, a browser pane goes to it itself and a web pane
    /// opens it in a browser pane beside it; an address that is no web page always goes to the
    /// system.
    pub(super) fn open_page_link(&mut self, pane: &str, url: &str, keys: Held, cx: &mut Context<Self>) {
        let Some((space, kind)) = self.spaces.iter().find_map(|s| s.all().find(|l| l.id == pane).map(|l| (s.id.clone(), l.kind.clone()))) else {
            self.log(format!("page link from {pane}, which no space holds: {url}"));
            return;
        };
        let settings = self.link_settings(Some(&space));
        let web = matches!(Target::from_address(url), Some(Target::Web(_)));
        let os = !web || settings.opens_in_os(keys);
        let mut record = json!({"pane": pane, "url": url, "keys": keys, "os": os});
        if os {
            // Opening an app or a script runs it: Finder shows it instead.
            let runs = match Target::from_address(url) {
                Some(Target::File { path, .. }) => chat_links::runs_when_opened(&path).then_some(path),
                _ => None,
            };
            record["opened"] = json!(if runs.is_some() { "reveal" } else { "system" });
            if self.hidden {
                record["skipped"] = json!(true);
            } else if let Some(path) = runs {
                cx.reveal_path(std::path::Path::new(&chat_links::expand_home(&path)));
            } else {
                cx.open_url(url);
            }
        } else if kind == "browser" {
            record["opened"] = json!("here");
            self.native.browser(pane, "opened", json!({"url": url}));
        } else {
            record["opened"] = json!("pane");
            record["beside"] = json!(pane);
            let (pane, url) = (pane.to_owned(), url.to_owned());
            self.send_layout(|req| ClientMsg::PaneOpen { req: Some(req), pane, dir: Some(wheel_proto::Dir::Right), url: Some(url), home: None, artifact: None, scope: None, focus: false, site: None });
        }
        self.log(format!("page link from {pane}: {record}"));
        self.links.last = Some(record);
    }
}

/// `path` made absolute from `dir` when it is relative.
fn in_dir(dir: Option<&str>, path: String) -> String {
    match dir {
        Some(dir) if !path.starts_with('/') && !path.starts_with('~') => format!("{}/{path}", dir.trim_end_matches('/')),
        _ => path,
    }
}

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
        _ => address.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::LinkState;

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

#[cfg(test)]
mod sweep_tests {
    use super::*;

    #[test]
    fn a_sweep_asks_again_about_unwatched_found_files_and_dirty_missing_ones() {
        let mut links = LinkState::default();
        let key = |p: &str| ("/p".to_owned(), p.to_owned());
        for (path, answer) in [("watched", Probe::Found("/p/watched".into())), ("unwatched", Probe::Found("/p/unwatched".into())), ("gone", Probe::Missing)] {
            links.note_watch(&key(path), answer != Probe::Missing, path == "watched");
            links.probes.borrow_mut().insert(key(path), answer);
        }
        assert_eq!(links.due(&HashSet::new()), [key("unwatched")]);
        let mut due = links.due(&HashSet::from(["/p".to_owned()]));
        due.sort();
        assert_eq!(due, [key("gone"), key("unwatched")]);
        links.note_watch(&key("unwatched"), false, false);
        assert!(links.due(&HashSet::new()).is_empty());
    }
}
