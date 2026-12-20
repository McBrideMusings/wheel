//! A terminal page: the term streamed on its own socket into the client's model (core
//! `TermModel`), painted by `wheel_views::terminal` as the Mac paints it, with the key bar the
//! on-screen keyboard lacks (esc, tab, a sticky ctrl, the arrows). A tap on the screen brings the
//! keyboard up; typed text, Delete and Return go to the program. As
//! `apple/iOS/Sources/TerminalPane.swift` does.
use crate::app::Phone;
use gpui::{
    App, Bounds, Context, InteractiveElement as _, MouseButton, ParentElement as _, Pixels, Point, ScrollDelta, ScrollWheelEvent, StatefulInteractiveElement as _, Styled as _, TextInputAutocapitalization, TextInputAutocorrection,
    TextInputConfig, TextInputKeyboardAppearance, WindowAppearance, TextInputSpellChecking, UTF16Selection, WeakEntity, Window, canvas, div, px, rgb, rgba,
};
use std::{collections::HashSet, ops::Range};
use wheel_gpui_core::{
    racks,
    term_stream::StreamEvent,
    terminal::{self as vt, CellMetrics, KeyInput, Look, TermModel},
};
use wheel_views::terminal::{Paint, cell_for, family, rgb_hsla};

/// The key bar's height, with its padding (TerminalPane.swift's KeyBar).
const KEY_BAR: f32 = 44.;

/// The phone draws a look's font size at 4/3 of its points, as the SwiftUI app's terminal does
/// (14 pt fits 33 columns across an iPhone 17's 402 pt).
const PHONE_FONT_SCALE: f64 = 4. / 3.;

/// One term the screen shows, of one server.
pub struct PhoneTerm {
    pub server: usize,
    pub model: TermModel,
    /// What the model draws with: its space's look, phone-scaled, in the light or dark appearance.
    pub look: Look,
    pub dark: bool,
    pub cell: CellMetrics,
    pub grid: (u16, u16),
    /// Scrolled distance not yet a whole line.
    scroll_rest: f64,
}

/// A term's key in `Phone::terms`: its server's index and its id.
pub fn term_key(server: usize, term: &str) -> String {
    format!("{server}/{term}")
}

impl Phone {
    /// What term `term` of `server`'s stream said goes to its model; its answers go back.
    pub(crate) fn term_event(&mut self, server: usize, term: &str, stream: u64, event: StreamEvent) {
        let Some(t) = self.terms.get_mut(&term_key(server, term)).filter(|t| t.model.stream_id == stream) else { return };
        t.model.receive(&event);
        if let Some(replies) = t.model.take_replies() {
            t.model.input(&replies);
        }
        let _ = t.model.take_clipboard();
    }

    /// A model for each terminal on the shown page and its neighbours, sized to the page; the
    /// grid goes to wheeld; a term no longer near the screen is detached.
    pub(crate) fn sync_terms(&mut self, window: &Window) {
        // The overview is dark whatever the system's appearance, as the SwiftUI app's is.
        let dark = self.overview.is_some() || matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
        let mut near: HashSet<String> = HashSet::new();
        let mut out: Vec<(usize, wheel_proto::ClientMsg)> = vec![];
        for (server, space, leaves) in self.near_leaves() {
            let mut look = self.term_looks.get(&crate::app::plugin_key(server, &space)).cloned().unwrap_or_default();
            look.font_size *= PHONE_FONT_SCALE;
            let (w, h) = self.term_area(window);
            for leaf in leaves.into_iter().filter(|l| l.kind == "terminal") {
                let Some(term) = leaf.term.clone() else { continue };
                let key = term_key(server, &term);
                near.insert(key.clone());
                let cell = cell_for(window, &family(&look), look.font_size, look.line_height);
                let grid = vt::grid_for(f64::from(w), f64::from(h), cell);
                if !self.terms.contains_key(&key) {
                    let Some(remote) = self.remotes.get(server) else { continue };
                    match TermModel::new(&term, grid.0, grid.1, &look, dark) {
                        Ok(mut model) => {
                            model.connect(&remote.endpoint, remote.term_events.clone());
                            log::info!("wheel-ios: attach {term} at {}x{}", grid.0, grid.1);
                            self.terms.insert(key.clone(), PhoneTerm { server, model, look: look.clone(), dark, cell, grid: (0, 0), scroll_rest: 0. });
                        }
                        Err(e) => log::error!("wheel-ios: no model for {term}: {e:?}"),
                    }
                }
                if let Some(t) = self.terms.get_mut(&key) {
                    if t.look != look || t.dark != dark {
                        if let Err(e) = t.model.restyle(&look, dark) {
                            log::error!("wheel-ios: restyle {term}: {e:?}");
                        }
                        (t.look, t.dark) = (look.clone(), dark);
                    }
                    t.cell = cell;
                    if t.grid != grid {
                        t.grid = grid;
                        if let Some(msg) = t.model.resize(grid.0, grid.1, cell) {
                            out.push((server, msg));
                        }
                    }
                }
            }
        }
        let gone: Vec<String> = self.terms.keys().filter(|k| !near.contains(*k)).cloned().collect();
        for key in gone {
            if let Some(t) = self.terms.remove(&key) {
                out.push((t.server, t.model.detach()));
            }
        }
        for (server, msg) in out {
            if let Some(remote) = self.remotes.get(server) {
                remote.send(&msg);
            }
        }
    }

    /// The shown page and its neighbours' panes, with their server and space, and those of the
    /// screen still being left.
    pub(crate) fn near_leaves(&self) -> Vec<(usize, String, Vec<wheel_gpui_core::layout::Leaf>)> {
        std::iter::once(&self.place()).chain(self.motion.kept()).filter_map(|p| self.leaves_at(p, true)).collect()
    }

    /// The panes screen `place` draws: the shown page and its neighbours', or with `overview` those the overview previews.
    pub(crate) fn leaves_at(&self, place: &crate::motion::Place, overview: bool) -> Option<(usize, String, Vec<wheel_gpui_core::layout::Leaf>)> {
        // The overview previews every pane of the space it shows, in place of the pages.
        if let Some(o) = place.overview.as_ref().filter(|_| overview) {
            let space = self.remotes.get(o.server)?.space(&o.space)?;
            return Some((o.server, o.space.clone(), Phone::pages(space)));
        }
        let crate::app::Route::Space { server, space, page } = &place.route else { return None };
        let space_now = self.remotes.get(*server)?.space(space)?;
        let near = (page.saturating_sub(1)..*page + 2).filter_map(|i| Phone::leaf_of(space_now, i, place.tray_open.as_deref())).collect();
        Some((*server, space.clone(), near))
    }

    /// The width and height a terminal's grid fills: the page under the header, above the key
    /// bar and the keyboard (or the pane pill while the keyboard is down).
    pub(crate) fn term_area(&self, window: &Window) -> (f32, f32) {
        let viewport = window.viewport_size();
        let safe = window.safe_area_insets();
        let h = viewport.height.as_f32() - crate::space::header_height(safe.top.as_f32()) - self.term_bottom(window) - KEY_BAR;
        (viewport.width.as_f32(), h.max(1.))
    }

    /// Room under the key bar: the keyboard while it is up, else the pane pill's zone.
    pub(crate) fn term_bottom(&self, window: &Window) -> f32 {
        let bottom = window.safe_area_insets().bottom.as_f32();
        if crate::space::keyboard_up(window) { bottom } else { bottom + crate::space::PILL_ZONE }
    }

    /// The terminal page of `term` of `server`.
    pub(crate) fn term_page(&mut self, server: usize, term: Option<&str>, shown: bool, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let key = term.map(|t| term_key(server, t));
        let (w, h) = self.term_area(window);
        let focused = shown && self.term_focus.is_focused(window);
        let dark = self.term_dark(key.as_deref(), window);
        let screen = self.term_screen(server, key.clone(), focused, w, h, 0., window, cx);
        let scroll_key = key.clone();
        let screen = screen
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                window.focus(&this.term_focus, cx);
                cx.notify();
            }))
            .on_scroll_wheel(cx.listener(move |this, e: &ScrollWheelEvent, _, cx| {
                if let Some(key) = &scroll_key {
                    this.term_scroll(key, e);
                    cx.notify();
                }
            }));
        div().w(px(w)).flex().flex_col().child(screen).child(self.key_bar(key, dark, cx))
    }

    /// Whether term `key` draws dark: as it was styled, else as the system's appearance.
    fn term_dark(&self, key: Option<&str>, window: &Window) -> bool {
        key.and_then(|k| self.terms.get(k)).map_or_else(|| matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark), |t| t.dark)
    }

    /// Term `key`'s screen, `w` by `h` points: its frame as the model holds it, and a word while it attaches.
    #[allow(clippy::too_many_arguments)] // each is a distinct input of the screen
    pub(crate) fn term_screen(&mut self, server: usize, key: Option<String>, focused: bool, w: f32, h: f32, corner: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let attached = key.as_ref().and_then(|k| self.terms.get(k)).is_some_and(|t| t.model.replayed());
        let held = key.as_ref().and_then(|k| self.terms.get(k)).map(|t| (t.look.clone(), t.dark));
        let (look, dark) = held.unwrap_or_else(|| (Look::default(), matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark)));
        let frame = key.as_ref().and_then(|k| self.terms.get_mut(k)).and_then(|t| t.model.frame().ok().map(|f| (f, t.cell)));
        let mut screen = div().id("term screen").relative().w(px(w)).h(px(h)).overflow_hidden().rounded(px(corner)).bg(rgb_hsla(look.palette(dark).background));
        if let Some((frame, cell)) = frame {
            let paint = Paint { family: family(&look), points: look.font_size as f32, cell, selection: look.palette(dark).selection, focused, blink_on: true, marked: None, corner };
            let (handle, weak, input_key) = (self.term_focus.clone(), cx.entity().downgrade(), key.clone().unwrap_or_default());
            screen = screen.child(
                canvas(|_, _, _| (), move |bounds, (), window, cx| {
                    let cursor = wheel_views::terminal::paint(bounds, &frame, &paint, window, cx);
                    if focused {
                        window.handle_input(&handle, TermInput { phone: weak.clone(), key: input_key.clone(), cursor }, cx);
                    }
                })
                .size_full(),
            );
        }
        if !attached {
            let words = if self.remotes.get(server).is_some_and(|r| r.up) { "Attaching…" } else { "Connecting…" };
            screen = screen.child(div().absolute().inset_0().flex().items_center().justify_center()
                .child(div().px(px(14.)).py(px(10.)).rounded(px(8.)).bg(rgb(racks::SURFACE_RAISED)).text_color(rgb(racks::TEXT_SECONDARY)).child(words)));
        }
        screen
    }

    /// The launch's `WHEEL_IOS_TYPE`, once the shown terminal has its screen: the page takes the
    /// keyboard and the text goes in through UIKit, as the software keyboard types it.
    pub(crate) fn type_when_attached(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((server, leaf)) = self.shown_pane().filter(|(_, l)| l.kind == "terminal") else { return };
        let attached = leaf.term.as_ref().and_then(|t| self.terms.get(&term_key(server, t))).is_some_and(|t| t.model.replayed());
        if !attached {
            return;
        }
        let Some(text) = self.start_typed.take() else { return };
        window.focus(&self.term_focus, cx);
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(crate::FOCUS_SETTLE).await;
            let sent = crate::type_into_first_responder(&text);
            log::info!("wheel-ios self-test: typed {text:?} into the terminal, sent={sent}");
        })
        .detach();
    }

    /// A vertical pan scrolls the history, or sends arrows to a program that reads them.
    fn term_scroll(&mut self, key: &str, e: &ScrollWheelEvent) {
        let ScrollDelta::Pixels(d) = e.delta else { return };
        // A mostly sideways pan turns the page instead.
        if d.x.as_f32().abs() > d.y.as_f32().abs() {
            return;
        }
        let Some(t) = self.terms.get_mut(key) else { return };
        t.scroll_rest += f64::from(d.y.as_f32()) / t.cell.height;
        let lines = t.scroll_rest.trunc() as isize;
        if lines == 0 {
            return;
        }
        t.scroll_rest -= lines as f64;
        if t.model.wheel_sends_arrows() {
            let key = if lines > 0 { "up" } else { "down" };
            let mut bytes = vec![];
            for _ in 0..lines.unsigned_abs() {
                bytes.extend(t.model.encode_key(&KeyInput { key, ..Default::default() }));
            }
            t.model.input(&bytes);
        } else {
            t.model.scroll(Some(-lines));
        }
    }

    /// The key bar, in the terminal's light or dark appearance (SwiftUI's `.bar` behind keys of
    /// the secondary label colour at 18%).
    fn key_bar(&self, key: Option<String>, dark: bool, cx: &mut Context<Self>) -> gpui::Div {
        let ctrl = self.ctrl_armed;
        let (strip, fill, text) = if dark { (racks::SURFACE_BAR, 0xEBEBF51C, 0xFFFFFF) } else { (0xF7F7F7, 0x3C3C431C, 0x000000) };
        let button = |label: &'static str, on: bool| {
            div().id(label).min_w(px(40.)).h(px(32.)).px(px(6.)).rounded(px(6.)).bg(if on { rgba((racks::ACCENT << 8) | 0x59) } else { rgba(fill) })
                .flex().items_center().justify_center().font_family(wheel_views::terminal::FONT).text_size(px(17.)).text_color(rgb(text)).child(label)
        };
        let send = |name: &'static str, key: Option<String>| {
            cx.listener(move |this: &mut Phone, _, _, cx| {
                if let Some(key) = &key {
                    this.term_key_press(key, name);
                    cx.notify();
                }
            })
        };
        div().h(px(KEY_BAR)).px(px(8.)).flex().flex_row().items_center().gap(px(6.)).bg(rgb(strip))
            .child(button("esc", false).on_click(send("escape", key.clone())))
            .child(button("tab", false).on_click(send("tab", key.clone())))
            .child(button("ctrl", ctrl).on_click(cx.listener(|this, _, _, cx| {
                this.ctrl_armed = !this.ctrl_armed;
                log::info!("wheel-ios: ctrl {}", if this.ctrl_armed { "armed" } else { "off" });
                cx.notify();
            })))
            .child(div().flex_1())
            .child(button("←", false).on_click(send("left", key.clone())))
            .child(button("↓", false).on_click(send("down", key.clone())))
            .child(button("↑", false).on_click(send("up", key.clone())))
            .child(button("→", false).on_click(send("right", key)))
    }

    /// A key bar key: its bytes as the program's keyboard mode encodes them.
    fn term_key_press(&mut self, key: &str, name: &str) {
        let control = std::mem::take(&mut self.ctrl_armed);
        let Some(t) = self.terms.get_mut(key) else { return };
        let bytes = t.model.encode_key(&KeyInput { key: name, control, ..Default::default() });
        t.model.scroll(None);
        t.model.input(&bytes);
    }

    /// Text the keyboard typed: with ctrl armed, a letter goes as its control key.
    fn term_typed(&mut self, key: &str, text: &str) {
        let control = std::mem::take(&mut self.ctrl_armed);
        let Some(t) = self.terms.get_mut(key) else { return };
        t.model.scroll(None);
        let mut chars = text.chars();
        if control && let (Some(c), None) = (chars.next(), chars.next()) && c.is_ascii_alphabetic() {
            let name = c.to_ascii_lowercase().to_string();
            let bytes = t.model.encode_key(&KeyInput { key: &name, control: true, ..Default::default() });
            t.model.input(&bytes);
            return;
        }
        // The keyboard's Return is a newline in the text; a terminal reads a carriage return.
        t.model.input(text.replace('\n', "\r").as_bytes());
    }

    fn term_bytes(&mut self, key: &str, bytes: &[u8]) {
        self.ctrl_armed = false;
        if let Some(t) = self.terms.get_mut(key) {
            t.model.scroll(None);
            t.model.input(bytes);
        }
    }
}

/// The software keyboard's way into a terminal: no editable text, only what is typed, Delete and Return.
struct TermInput {
    phone: WeakEntity<Phone>,
    key: String,
    cursor: Bounds<Pixels>,
}

impl gpui::InputHandler for TermInput {
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut App) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }
    fn marked_text_range(&mut self, _: &mut Window, _: &mut App) -> Option<Range<usize>> {
        None
    }
    fn text_for_range(&mut self, _: Range<usize>, _: &mut Option<Range<usize>>, _: &mut Window, _: &mut App) -> Option<String> {
        Some(String::new())
    }
    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut App) {
        let key = self.key.clone();
        let text = text.to_owned();
        let _ = self.phone.update(cx, |phone, cx| {
            phone.term_typed(&key, &text);
            cx.notify();
        });
    }
    fn delete_backward(&mut self, _: &mut Window, cx: &mut App) {
        let key = self.key.clone();
        let _ = self.phone.update(cx, |phone, cx| {
            phone.term_bytes(&key, b"\x7f");
            cx.notify();
        });
    }
    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, _: &str, _: Option<Range<usize>>, _: &mut Window, _: &mut App) {}
    fn unmark_text(&mut self, _: &mut Window, _: &mut App) {}
    fn bounds_for_range(&mut self, _: Range<usize>, _: &mut Window, _: &mut App) -> Option<Bounds<Pixels>> {
        Some(self.cursor)
    }
    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut App) -> Option<usize> {
        None
    }
    fn text_input_config(&mut self, _: &mut Window, _: &mut App) -> TextInputConfig {
        TextInputConfig {
            autocorrection: TextInputAutocorrection::No,
            spell_checking: TextInputSpellChecking::No,
            autocapitalization: TextInputAutocapitalization::None,
            smart_insert_delete: Some(false),
            keyboard_appearance: TextInputKeyboardAppearance::Dark,
            ..TextInputConfig::default()
        }
    }
    fn submit_text_input(&mut self, _: &mut Window, cx: &mut App) {
        let key = self.key.clone();
        let _ = self.phone.update(cx, |phone, cx| {
            phone.term_bytes(&key, b"\r");
            cx.notify();
        });
    }
}
