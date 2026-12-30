//! Terminal panes, drawn by GPUI from the client's own model of each term (ADR-0056): one
//! `TermModel` per term id, shared by every pane that shows it (a mirror), fed by the term's own
//! stream to wheeld. Keys, IME text, pastes, mouse reports and dropped files go back on that
//! stream; a pane's grid goes as `term_resize` on the window's connection, held while the grid moves or a window edge
//! is dragged and sent once, as the grid the move ended at.
use super::*;
use gpui::{InputHandler, ScrollWheelEvent, UTF16Selection, WeakEntity, WindowAppearance};
use std::path::PathBuf;
use std::time::Instant;
use wheel_gpui_core::term_stream::StreamEvent;
use wheel_proto::TermStreamMsg;
use wheel_gpui_core::terminal::{self as vt, CellMetrics, KeyInput, Look, MouseAction, PADDING_X, PADDING_Y, ResizeHold, TermModel};

pub use wheel_views::terminal::{FONT, fonts};
const BLINK_MS: u64 = 600;
/// Grids a pane keeps in its history for the hidden check.
const GRIDS_KEPT: usize = 32;

/// One drawn terminal pane: the term it shows, where its body is, and its own state.
#[derive(Debug, Clone)]
pub struct TermPane {
    pub term: String,
    pub space: Option<String>,
    /// ⌘= / ⌘- on this pane, over its space's size; ⌘0 clears it.
    pub font_size: Option<f64>,
    /// The body under the title row, in window points: x, y, width, height.
    pub body: [f32; 4],
    pub cell: CellMetrics,
    pub grid: (u16, u16),
    /// Every grid the pane drew at, oldest first.
    pub grids: Vec<(u16, u16)>,
    /// Where a selecting drag began, while one goes on.
    anchor: Option<(u16, u16)>,
    /// A mouse report press is held: moves and the release go to the program.
    reporting: bool,
    /// Scrolled distance not yet a whole line.
    scroll_rest: f64,
}

/// One channel every term stream of a window reports on: the streams hold the sender, and the
/// window's pump (`crate::pump`) takes the receiver once and hands each event to the client.
pub struct TermEvents {
    pub sender: wheel_gpui_core::term_stream::Events,
    pub receiver: Option<futures::channel::mpsc::UnboundedReceiver<(String, u64, StreamEvent)>>,
}

impl Default for TermEvents {
    fn default() -> Self {
        let (sender, receiver) = futures::channel::mpsc::unbounded();
        Self { sender, receiver: Some(receiver) }
    }
}

#[derive(Default)]
pub struct Terms {
    pub models: HashMap<String, TermModel>,
    /// Where every term's stream reports.
    pub events: TermEvents,
    pub panes: HashMap<String, TermPane>,
    pub looks: HashMap<String, Look>,
    pub hold: ResizeHold,
    pub dark: bool,
    /// IME text being composed in a pane: drawn at its cursor, sent once committed.
    pub marked: Option<(String, String)>,
    /// Every `term_resize` sent, per term.
    pub sent_grids: HashMap<String, Vec<(u16, u16)>>,
    /// The viewport's text, per term, as it last drew.
    pub texts: HashMap<String, String>,
    /// The pane holding the keyboard at the last frame, for focus reports.
    pub focused: Option<String>,
    /// When the cursor last went solid: a key restarts the blink.
    blink_from: Option<Instant>,
    /// Text a program copied (OSC 52), for the window to put on the system clipboard.
    pub clipboard: Option<String>,
}

impl Terms {
    pub fn look(&self, space: Option<&str>) -> Look {
        space.and_then(|s| self.looks.get(s)).cloned().unwrap_or_default()
    }
}

use wheel_views::terminal::{cell_for, family};

/// A terminal pane's body in window points (x, y, width, height): the pane under its title row,
/// inside the 1 pt border `pane_element` draws on every edge. The grid is sized from this, so it
/// is the end rect at once, never a frame behind the paint.
pub(super) fn body_of(r: Rect) -> [f32; 4] {
    [r.x + 1., r.y + TITLE + 1., (r.w - 2.).max(1.), (r.h - TITLE - 2.).max(1.)]
}

impl Client {
    /// A terminal pane for the debug state: what it shows, its grids, and the look it draws in.
    pub(super) fn term_json(&self, pane: &str) -> serde_json::Value {
        let Some(p) = self.terms.panes.get(pane) else { return serde_json::Value::Null };
        let look = self.terms.look(p.space.as_deref());
        serde_json::json!({
            "term": p.term,
            "space": p.space,
            "viewport": self.terms.texts.get(&p.term),
            "cols": p.grid.0, "rows": p.grid.1,
            "grids": p.grids.iter().map(|g| [g.0, g.1]).collect::<Vec<_>>(),
            "sent_grids": self.terms.sent_grids.get(&p.term).map(|g| g.iter().map(|g| [g.0, g.1]).collect::<Vec<_>>()).unwrap_or_default(),
            "body": p.body,
            "cell": [p.cell.width, p.cell.height],
            "focused": self.terms.focused.as_deref() == Some(pane),
            "font_family": family(&look),
            "font_size": p.font_size.unwrap_or(look.font_size),
            "theme": format!("{:?}", look.theme).to_lowercase(),
            "cursor": format!("{:?}", look.cursor).to_lowercase(),
            "cursor_blink": look.cursor_blink,
            "dark": self.terms.dark,
            "attached": self.terms.models.contains_key(&p.term),
            "marked": self.terms.marked.as_ref().filter(|(m, _)| m == pane).map(|(_, t)| t),
        })
    }

    /// What term `id`'s stream said goes to its model; the term's answers to the program's queries
    /// go back on the stream.
    pub fn term_event(&mut self, id: &str, stream: u64, event: StreamEvent) {
        // A term drawn alone for a shot answers no query and copies nothing: the windows the
        // person sees do both.
        let alone = self.solo.is_some();
        // What a stream this model has replaced still had queued: the new stream resends it.
        let Some(model) = self.terms.models.get_mut(id).filter(|m| m.stream_id == stream) else { return };
        model.receive(&event);
        if let Some(replies) = model.take_replies().filter(|_| !alone) {
            model.input(&replies);
        }
        if let Some(text) = model.take_clipboard().filter(|_| !alone) {
            self.terms.clipboard = Some(text);
        }
        if let StreamEvent::Said(TermStreamMsg::Attached { cols, rows, .. }) = event
            && cols > 0
            && rows > 0
        {
            self.solo_term_attached(id, cols, rows);
        }
    }

    /// Draw again, on the next frame, the pages that show one of `terms` in an embed.
    pub(crate) fn redraw_term_embeds(&mut self, terms: &HashSet<String>) {
        for host in self.term_embed_hosts(Some(terms)) {
            self.bodies.redraw_page(&host);
        }
    }

    /// The plugin panes whose Terminal embeds show one of `terms`, or any term with none named. A
    /// page is drawn from its cache until told otherwise, so output in an embed has to say which.
    pub(super) fn term_embed_hosts(&self, terms: Option<&HashSet<String>>) -> HashSet<String> {
        self.terms.panes.iter()
            .filter(|(_, pane)| terms.is_none_or(|t| t.contains(&pane.term)))
            .filter_map(|(key, _)| key.split_once('#').map(|(host, _)| host.to_owned()))
            .collect()
    }

    /// A new connection may come with a new credential: each term the panes draw streams again,
    /// resuming where it stopped.
    pub(super) fn reattach_terms(&mut self) {
        for model in self.terms.models.values_mut() {
            model.connect(&self.endpoint, self.terms.events.sender.clone());
        }
    }

    /// A space's `terminal.*` settings: its panes redraw in the new look.
    pub(super) fn set_term_look(&mut self, space: &str, look: Look) {
        if self.terms.looks.get(space) == Some(&look) {
            return;
        }
        self.terms.looks.insert(space.to_owned(), look.clone());
        let dark = self.terms.dark;
        let terms: HashSet<String> = self.terms.panes.values().filter(|p| p.space.as_deref() == Some(space)).map(|p| p.term.clone()).collect();
        for term in terms {
            if let Some(model) = self.terms.models.get_mut(&term) {
                let _ = model.restyle(&look, dark);
            }
        }
    }

    /// A window edge is dragged or let go (`appkit::live_resize`).
    pub fn set_live_resize(&mut self, on: bool) {
        self.terms.hold.set_live_resize(on);
    }

    /// Every drawn terminal pane, and every Terminal embed of a drawn plugin pane (under its own
    /// key), gets a model (attached on first sight) and its grid; the grid goes to wheeld unless a
    /// move holds it; a term no space shows and no embed draws any more is detached.
    pub(super) fn sync_terms(&mut self, layers: &[Layer], window: &Window) {
        self.terms.hold.set_moving(self.resizes_wanted());
        let dark = matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
        if dark != self.terms.dark {
            self.terms.dark = dark;
            for pane in self.terms.panes.values() {
                let look = self.terms.look(pane.space.as_deref());
                if let Some(model) = self.terms.models.get_mut(&pane.term) {
                    let _ = model.restyle(&look, dark);
                }
            }
        }
        let space = self.space_id.clone();
        let mut out = vec![];
        let mut drawn: Vec<String> = vec![];
        // Each drawn terminal: its pane or embed key, its body in window points, and its term.
        let mut sites: Vec<(String, [f32; 4], String)> = layers.iter().flat_map(|l| l.leaves.iter())
            .filter(|p| p.leaf.kind == "terminal" && !self.quarantine.isolates_pane(&p.leaf.id))
            .filter_map(|p| Some((p.leaf.id.clone(), body_of(p.rect), p.leaf.term.clone()?))).collect();
        let hosts = self.embed_hosts(layers.iter().flat_map(|l| l.leaves.iter()));
        sites.extend(self.embed_terms(&hosts));
        let embedded: HashSet<String> = sites.iter().map(|(_, _, term)| term.clone()).collect();
        for (id, body, term) in sites {
            let look = self.terms.look(space.as_deref());
            let pane = self.terms.panes.entry(id.clone()).or_insert_with(|| TermPane {
                term: term.clone(), space: space.clone(), font_size: None, body: [0.; 4], cell: CellMetrics { width: 1., height: 1. }, grid: (0, 0), grids: vec![], anchor: None, reporting: false, scroll_rest: 0.,
            });
            if pane.term != term {
                pane.term = term.clone();
                pane.anchor = None;
            }
            pane.space = space.clone();
            pane.cell = cell_for(window, &family(&look), pane.font_size.unwrap_or(look.font_size), look.line_height);
            pane.body = body;
            let grid = vt::grid_for(f64::from(pane.body[2]), f64::from(pane.body[3]), pane.cell);
            if pane.grid != grid {
                pane.grid = grid;
                pane.grids.push(grid);
                if pane.grids.len() > GRIDS_KEPT {
                    pane.grids.remove(0);
                }
            }
            if !self.terms.models.contains_key(&term)
                && let Ok(mut model) = TermModel::new(&term, grid.0, grid.1, &look, dark)
            {
                model.connect(&self.endpoint, self.terms.events.sender.clone());
                self.terms.models.insert(term.clone(), model);
            }
            drawn.push(id);
        }
        // A mirrored term takes the grid of the pane with the keyboard, else the first drawn. A
        // pane drawn alone for a shot sizes nothing: it draws the term at the size wheeld gave it.
        if !self.terms.hold.held() && self.solo.is_none() {
            let mut sized: HashSet<String> = HashSet::new();
            let first = self.keyboard_target().into_iter().filter(|f| drawn.contains(f)).chain(drawn.iter().cloned()).collect::<Vec<_>>();
            for id in first {
                let Some(pane) = self.terms.panes.get(&id) else { continue };
                if !sized.insert(pane.term.clone()) {
                    continue;
                }
                let (term, (cols, rows), cell) = (pane.term.clone(), pane.grid, pane.cell);
                if let Some(msg) = self.terms.models.get_mut(&term).and_then(|m| m.resize(cols, rows, cell)) {
                    self.terms.sent_grids.entry(term).or_default().push((cols, rows));
                    out.push(msg);
                }
            }
        }
        self.native.stream_focus(self.focus.current.as_deref().filter(|_| self.handle.is_focused(window)));
        // Focus reports: the pane holding the keyboard now, against the last frame's.
        let keyboard = self.keyboard_target().filter(|f| drawn.contains(f) && self.handle.is_focused(window));
        if keyboard != self.terms.focused {
            for (pane, gained) in [(self.terms.focused.clone(), false), (keyboard.clone(), true)] {
                if let Some(model) = pane.and_then(|p| self.terms.panes.get(&p)).and_then(|p| self.terms.models.get(&p.term)) {
                    let bytes = model.encode_focus(gained);
                    if !bytes.is_empty() {
                        model.input(&bytes);
                    }
                }
            }
            self.terms.focused = keyboard;
            self.terms.blink_from = Some(Instant::now());
        }
        if !self.awaiting_layout {
            let alive: HashSet<&str> = self.spaces.iter().flat_map(|s| s.shown()).chain(self.solo_leaf()).filter_map(|l| l.term.as_deref()).chain(embedded.iter().map(String::as_str)).collect();
            let gone: Vec<String> = self.terms.models.keys().filter(|t| !alive.contains(t.as_str())).cloned().collect();
            for term in gone {
                if let Some(model) = self.terms.models.remove(&term) {
                    out.push(model.detach());
                }
                self.terms.texts.remove(&term);
                self.terms.sent_grids.remove(&term);
            }
            let panes: HashSet<&str> = self.spaces.iter().flat_map(|s| s.shown()).map(|l| l.id.as_str()).chain(drawn.iter().map(String::as_str)).collect();
            self.terms.panes.retain(|id, _| panes.contains(id.as_str()));
        }
        for msg in out {
            self.send(&msg);
        }
    }

    /// The cell under a window point in `pane`, clamped to its grid.
    fn term_cell(&self, pane: &str, at: Point<Pixels>) -> Option<(u16, u16)> {
        let p = self.terms.panes.get(pane)?;
        let x = (f64::from(f32::from(at.x) - p.body[0]) - PADDING_X) / p.cell.width;
        let y = (f64::from(f32::from(at.y) - p.body[1]) - PADDING_Y) / p.cell.height;
        let clamp = |v: f64, n: u16| v.floor().clamp(0., f64::from(n.saturating_sub(1))) as u16;
        Some((clamp(x, p.grid.0), clamp(y, p.grid.1)))
    }

    /// A mouse event's bytes for the program, when it reads the mouse.
    fn term_report(&mut self, pane: &str, action: MouseAction, button: Option<vt::MouseButton>, at: Point<Pixels>, m: gpui::Modifiers) -> bool {
        let Some(p) = self.terms.panes.get(pane) else { return false };
        let (body, cell) = (p.body, p.cell);
        let Some(model) = self.terms.models.get_mut(&p.term) else { return false };
        if !model.tracks_mouse() {
            return false;
        }
        let bytes = model.encode_mouse(action, button, f64::from(f32::from(at.x) - body[0]), f64::from(f32::from(at.y) - body[1]), f64::from(body[2]), f64::from(body[3]), cell, m.shift, m.control, m.alt);
        if !bytes.is_empty() {
            model.input(&bytes);
        }
        true
    }

    fn term_mouse_down(&mut self, pane: &str, e: &MouseDownEvent) {
        self.focus_pane(pane);
        if !e.modifiers.shift && self.term_report(pane, MouseAction::Press, Some(vt::MouseButton::Left), e.position, e.modifiers) {
            if let Some(p) = self.terms.panes.get_mut(pane) {
                p.reporting = true;
                p.anchor = None;
            }
            return;
        }
        let Some(cell) = self.term_cell(pane, e.position) else { return };
        let Some(p) = self.terms.panes.get_mut(pane) else { return };
        p.reporting = false;
        let Some(model) = self.terms.models.get_mut(&p.term) else { return };
        match e.click_count {
            1 => {
                model.clear_selection();
                p.anchor = Some(cell);
            }
            n => {
                p.anchor = None;
                let Ok(frame) = model.frame() else { return };
                let Some(row) = frame.rows.get(usize::from(cell.1)) else { return };
                let (from, to) = if n == 2 { vt::word_at(row, cell.0) } else { (0, frame.cols.saturating_sub(1)) };
                let _ = model.select((from, cell.1), (to, cell.1));
            }
        }
    }

    fn term_mouse_move(&mut self, pane: &str, e: &MouseMoveEvent) -> bool {
        let Some(p) = self.terms.panes.get(pane) else { return false };
        let (reporting, anchor) = (p.reporting, p.anchor);
        let held = e.pressed_button == Some(MouseButton::Left);
        if reporting || (!held && anchor.is_none()) {
            // Button-event and any-event tracking (1002, 1003) want the moves; the encoder drops the rest.
            self.term_report(pane, MouseAction::Motion, held.then_some(vt::MouseButton::Left), e.position, e.modifiers);
            return false;
        }
        let (Some(anchor), true) = (anchor, held) else { return false };
        let Some(cell) = self.term_cell(pane, e.position) else { return false };
        let term = p.term.clone();
        if let Some(model) = self.terms.models.get_mut(&term) {
            let _ = model.select(anchor, cell);
        }
        true
    }

    fn term_mouse_up(&mut self, pane: &str, e: &MouseUpEvent) {
        let Some(p) = self.terms.panes.get_mut(pane) else { return };
        let reporting = std::mem::take(&mut p.reporting);
        p.anchor = None;
        if reporting {
            self.term_report(pane, MouseAction::Release, Some(vt::MouseButton::Left), e.position, e.modifiers);
        }
    }

    fn term_scroll(&mut self, pane: &str, e: &ScrollWheelEvent) {
        let Some(p) = self.terms.panes.get_mut(pane) else { return };
        let height = p.cell.height;
        p.scroll_rest += f64::from(f32::from(e.delta.pixel_delta(px(height as f32)).y)) / height;
        let lines = p.scroll_rest.trunc() as isize;
        if lines == 0 {
            return;
        }
        p.scroll_rest -= lines as f64;
        let term = p.term.clone();
        let button = if lines > 0 { vt::MouseButton::WheelUp } else { vt::MouseButton::WheelDown };
        let mut reported = false;
        for _ in 0..lines.unsigned_abs() {
            reported = self.term_report(pane, MouseAction::Press, Some(button), e.position, e.modifiers);
            if !reported {
                break;
            }
        }
        if reported {
            return;
        }
        let Some(model) = self.terms.models.get_mut(&term) else { return };
        if model.wheel_sends_arrows() {
            let key = if lines > 0 { "up" } else { "down" };
            let mut bytes = vec![];
            for _ in 0..lines.unsigned_abs() {
                bytes.extend(model.encode_key(&KeyInput { key, ..Default::default() }));
            }
            model.input(&bytes);
        } else {
            model.scroll(Some(-lines));
        }
    }

    /// Text the keyboard layout or an input method made, typed into the pane's term.
    fn term_text(&mut self, pane: &str, text: &str) {
        if self.paused() {
            return;
        }
        self.terms.marked = None;
        self.terms.blink_from = Some(Instant::now());
        self.dismiss_terminal_dictation(pane);
        let Some(model) = self.terms.panes.get(pane).and_then(|p| self.terms.models.get_mut(&p.term)) else { return };
        model.scroll(None);
        model.input(text.as_bytes());
    }

    /// Text typed through the debug server, as the keyboard types it.
    pub(super) fn term_type(&mut self, pane: &str, text: &str) -> bool {
        if !self.terms.panes.contains_key(pane) {
            return false;
        }
        self.term_text(pane, text);
        true
    }

    /// What terminal pane `pane` last drew.
    pub fn terminal_text(&self, pane: &str) -> Option<String> {
        self.terms.panes.get(pane).and_then(|p| self.terms.texts.get(&p.term)).cloned()
    }

    /// Dictated words, pasted at the cursor as one line, so nothing runs until the person presses
    /// Return.
    pub(super) fn term_paste_line(&mut self, pane: &str, text: &str) -> bool {
        if self.paused() {
            return false;
        }
        let Some(model) = self.terms.panes.get(pane).and_then(|p| self.terms.models.get_mut(&p.term)) else { return false };
        model.scroll(None);
        let line: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let bytes = model.encode_paste(&line);
        model.input(&bytes);
        true
    }

    /// Files dropped on a terminal pane type their shell-escaped paths.
    pub(super) fn term_drop(&mut self, pane: &str, paths: &[PathBuf]) -> bool {
        let paths: Vec<String> = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        if paths.is_empty() || !self.terms.panes.contains_key(pane) {
            return false;
        }
        self.focus_pane(pane);
        self.term_text(pane, &vt::drop_text(&paths));
        true
    }

    /// A key on a terminal pane after Wheel's own keymap: the terminal's own ⌘ keys, then the bytes
    /// the program reads. A plain printable key returns false: GPUI hands it to the input handler,
    /// which types the layout's or the input method's text.
    pub(super) fn term_key(&mut self, pane: &str, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let k = &e.keystroke;
        let m = k.modifiers;
        let Some(term) = self.terms.panes.get(pane).map(|p| p.term.clone()) else { return false };
        self.terms.blink_from = Some(Instant::now());
        self.dismiss_terminal_dictation(pane);
        // ⌘R is Wheel's, even while the reload cannot run: the program never reads it.
        if crate::keymap::KeyChord::from_keystroke(k).is_some_and(|chord| self.keymap.action(&chord) == Some("reload-pane")) {
            return true;
        }
        if m.platform && !m.control && !m.alt {
            let resize = |this: &mut Self, size: Option<f64>| {
                if let Some(p) = this.terms.panes.get_mut(pane) {
                    p.font_size = size.map(|s| s.clamp(6., 72.));
                }
                true
            };
            let current = || {
                let p = &self.terms.panes[pane];
                p.font_size.unwrap_or_else(|| self.terms.look(p.space.as_deref()).font_size)
            };
            match k.key.as_str() {
                "c" if !m.shift => {
                    if let Some(text) = self.terms.models.get(&term).and_then(|m| m.selection_text()) {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                    return true;
                }
                "v" if !m.shift => {
                    let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return true };
                    if let Some(model) = self.terms.models.get_mut(&term) {
                        model.scroll(None);
                        let bytes = model.encode_paste(&text);
                        model.input(&bytes);
                    }
                    return true;
                }
                "a" if !m.shift => {
                    if let Some(model) = self.terms.models.get_mut(&term) {
                        let _ = model.select_all();
                    }
                    return true;
                }
                "=" | "+" => {
                    let size = current() + 1.;
                    return resize(self, Some(size));
                }
                "-" => {
                    let size = current() - 1.;
                    return resize(self, Some(size));
                }
                "0" => return resize(self, None),
                _ => {}
            }
        }
        if self.terms.marked.as_ref().is_some_and(|(p, _)| p == pane) {
            return false;
        }
        let Some(model) = self.terms.models.get_mut(&term) else { return false };
        let named = k.key.chars().count() > 1 && k.key != "space";
        let encoded = named || m.control || m.platform || (m.alt && model.option_as_alt) || (k.key == "space" && (m.control || m.alt));
        if !encoded {
            return false;
        }
        let bytes = model.encode_key(&KeyInput { key: &k.key, text: k.key_char.as_deref(), shift: m.shift, control: m.control, alt: m.alt, command: m.platform, release: false, repeat: e.is_held });
        if bytes.is_empty() {
            // A ⌘ key the program reads nothing for goes on along the window (the menu's).
            return !m.platform;
        }
        model.scroll(None);
        model.input(&bytes);
        true
    }

    /// Over a terminal's last lines while dictation works for it: the model prompt, else the note.
    fn terminal_dictation(&self, owner: &str, height: f32, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let dictation = &self.speech.dictation;
        let content = if dictation.prompt_for(owner) {
            // As tall as its words: a terminal is often narrower than a composer.
            composer::dictation_prompt(owner, dictation, &self.speech.manage.chosen, &self.controls, cx).h_auto()
        } else {
            let note = self.dictation_note(owner)?;
            div().px_2().py_1().rounded_sm().bg(rgb(crate::racks::SURFACE_CARD)).border_1().border_color(rgb(crate::racks::LINE_HAIRLINE))
                .text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(note)
        };
        // No taller than the terminal: a longer prompt scrolls, from its buttons at the top.
        Some(div().id(gpui::ElementId::Name(format!("dictation-over-{owner}").into())).absolute().bottom_1().left_1().right_1()
            .max_h(px(height - 8.)).overflow_y_scroll()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(content))
    }

    /// Terminal pane or embed `id`'s body, `height` tall: the model's viewport drawn cell by cell,
    /// its cursor, the input method's text, and the mouse, scroll and drop handlers.
    pub(super) fn term_element(&mut self, id: &str, height: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let id = id.to_owned();
        let Some(pane) = self.terms.panes.get(&id).cloned() else { return div() };
        let look = self.terms.look(pane.space.as_deref());
        let dark = self.terms.dark;
        let selection = look.palette(dark).selection;
        let focused = self.terms.focused.as_deref() == Some(id.as_str());
        let active = window.is_window_active();
        let Some(model) = self.terms.models.get_mut(&pane.term) else { return div() };
        let Ok(frame) = model.frame() else { return div() };
        self.terms.texts.insert(pane.term.clone(), frame.text());
        // The cursor blinks only in the focused pane of the active window, so a hidden window's
        // pictures always hold a solid cursor.
        let blinks = focused && active && frame.cursor.blinking;
        let blink_on = if blinks {
            let since = self.terms.blink_from.map_or(0, |t| t.elapsed().as_millis() as u64);
            self.redraw_in(BLINK_MS - since % BLINK_MS, cx);
            (since / BLINK_MS).is_multiple_of(2)
        } else {
            true
        };
        let marked = self.terms.marked.as_ref().filter(|(p, _)| *p == id).map(|(_, t)| t.clone());
        let fam = family(&look);
        let points = pane.font_size.unwrap_or(look.font_size) as f32;
        let cell = pane.cell;
        let handle = self.handle.clone();
        let weak = cx.entity().downgrade();
        let input_pane = id.clone();
        let selection_colour = selection;
        let paint = canvas(|_, _, _| (), move |bounds, (), window, cx| {
            let look = wheel_views::terminal::Paint { family: fam.clone(), points, cell, selection: selection_colour, focused, blink_on, marked: marked.clone(), corner: 0. };
            let cursor_bounds = wheel_views::terminal::paint(bounds, &frame, &look, window, cx);
            if focused {
                window.handle_input(&handle, TermInput { client: weak.clone(), pane: input_pane.clone(), cursor: cursor_bounds }, cx);
            }
        })
        .size_full();
        let (down, moved, up, up_out, scrolled) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
        let el = div()
            .relative()
            // The pane gives its body no height of its own.
            .w_full().h(px(height))
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                this.term_mouse_down(&down, e);
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                if this.term_mouse_move(&moved, e) {
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(move |this, e: &MouseUpEvent, _, cx| {
                this.term_mouse_up(&up, e);
                cx.notify();
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(move |this, e: &MouseUpEvent, _, cx| {
                this.term_mouse_up(&up_out, e);
                cx.notify();
            }))
            .on_scroll_wheel(cx.listener(move |this, e: &ScrollWheelEvent, _, cx| {
                this.term_scroll(&scrolled, e);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(paint);
        let key = format!("term:{id}");
        let el = el.children(self.terminal_dictation(&key, height, cx));
        let over = self.file_drag.as_ref().is_some_and(|(k, _)| *k == key);
        composer::drop_target(Some(&key), over, |client, key, paths, _, _| {
            if let Some(pane) = key.strip_prefix("term:") {
                client.term_drop(pane, paths);
            }
        }, el, cx)
    }
}

/// The input method's way into a terminal pane (Zed's `TerminalInputHandler`): there is no
/// editable text, only the composing text drawn at the cursor and what is committed.
struct TermInput {
    client: WeakEntity<Client>,
    pane: String,
    cursor: Bounds<Pixels>,
}

impl InputHandler for TermInput {
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut App) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }
    fn marked_text_range(&mut self, _: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        let client = self.client.upgrade()?;
        let c = client.read(cx);
        c.terms.marked.as_ref().filter(|(p, t)| *p == self.pane && !t.is_empty()).map(|(_, t)| 0..t.encode_utf16().count())
    }
    fn text_for_range(&mut self, _: Range<usize>, _: &mut Option<Range<usize>>, _: &mut Window, _: &mut App) -> Option<String> {
        None
    }
    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut App) {
        let pane = self.pane.clone();
        let text = text.to_owned();
        let _ = self.client.update(cx, |c, cx| {
            c.term_text(&pane, &text);
            cx.notify();
        });
    }
    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, _: &mut Window, cx: &mut App) {
        let pane = self.pane.clone();
        let text = text.to_owned();
        let _ = self.client.update(cx, |c, cx| {
            c.terms.marked = (!text.is_empty()).then_some((pane, text));
            cx.notify();
        });
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut App) {
        let _ = self.client.update(cx, |c, cx| {
            c.terms.marked = None;
            cx.notify();
        });
    }
    fn bounds_for_range(&mut self, _: Range<usize>, _: &mut Window, _: &mut App) -> Option<Bounds<Pixels>> {
        Some(self.cursor)
    }
    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut App) -> Option<usize> {
        None
    }
    fn apple_press_and_hold_enabled(&mut self) -> bool {
        false
    }
}
