//! The pane picker an empty pane draws, a capped column centred in the pane: the folder, the shortcut
//! tiles, the search field, one list of every pane type under it, and the key hints at the foot.
use super::*;
use crate::pane_picker::{self, Hit, Item, Kind};

const MARGIN: f32 = 13.;
const BUTTONS_H: f32 = 82.;
const FIELD_H: f32 = 36.;
const GAP: f32 = 10.;
const DIR_H: f32 = 36.;
const ROW_H: f32 = 30.;
const MAX_W: f32 = 560.;
const MAX_H: f32 = 640.;
/// The icon of a plugin that names none, or one Lucide lacks.
const PLUGIN_ICON: &str = "puzzle";

/// The picker's width and height in a pane body: capped, else the body less a margin all round.
fn column_size(width: f32, height: f32) -> (f32, f32) {
    ((width - 2. * MARGIN).clamp(0., MAX_W), (height - 2. * MARGIN).clamp(0., MAX_H))
}

/// What a list row leads with: the item's tile, or the indent of a pane under its plugin.
#[derive(Clone, Copy, PartialEq)]
enum Lead {
    Tile,
    Indent,
}

impl Client {
    /// Empty pane `pane`'s picker over its body (`width` × `height`, under the pane's title row).
    pub(super) fn picker_element(&self, pane: &str, width: f32, height: f32, cx: &mut Context<Client>) -> gpui::Div {
        let picker = self.pane_pickers.get(pane).cloned().unwrap_or_default();
        let (column, tall) = column_size(width, height);
        let typing = !picker.query.is_empty();
        // The field draws as holding the keys only in the pane that has them.
        let keyed = picker.field_focused && self.focus.current.as_deref() == Some(pane);
        let total = self.picker_items(pane).len();
        let hits = if typing { self.picker_hits(pane) } else { vec![] };
        let shown = if typing { hits.len() } else { total };

        let quick = self.picker_buttons(pane);
        // A button too narrow for its name shows the tile and its key alone.
        let named = (column - 8. * (quick.len() as f32 - 1.)) / quick.len() as f32 >= 56.;
        let mut buttons = div().flex().gap(px(8.)).h(rems(BUTTONS_H / 16.)).w(px(column)).relative();
        let at_rest = self.picker_at_rest(pane);
        for (n, (item, found)) in quick.into_iter().enumerate() {
            // At rest the tile Return opens carries the accent border.
            let ready = item.id == at_rest.id && !typing && keyed;
            let (pid, open) = (pane.to_owned(), item.clone());
            let mut b = div().id(gpui::ElementId::Name(format!("picker-button-{pane}-{}", item.id).into())).flex_1().min_w(px(0.)).h_full().rounded_md()
                .flex().flex_col().items_center().justify_center().gap_1().overflow_hidden()
                .bg(rgb(crate::racks::SURFACE_CONTROL)).border_1().border_color(rgb(if ready { crate::racks::ACCENT } else { crate::racks::LINE_HAIRLINE })).text_color(rgb(crate::racks::TEXT_PRIMARY))
                .child(self.picker_tile(&item, 20., 5., 8., cx))
                .children(named.then(|| div().text_sm().whitespace_nowrap().child(item.name.clone())))
                .child(div().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(format!("⌘{}", n + 1)));
            if found {
                b = b.cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.focus_pane(&pid);
                    this.picker_open(&pid, &open);
                    cx.notify();
                }));
            } else {
                b = b.opacity(0.4);
            }
            buttons = buttons.child(b);
        }
        buttons = buttons.child(recorded(pane, "picker-buttons", &self.controls));

        let caret = || div().w(px(1.)).h(px(16.)).bg(rgb(crate::racks::ACCENT));
        let mut text = div().flex_1().min_w(px(0.)).flex().items_center().overflow_hidden().whitespace_nowrap();
        if typing {
            text = text.child(div().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(picker.query.clone()));
            if keyed {
                text = text.child(caret());
            }
        } else {
            if keyed {
                text = text.child(caret()).child(div().w(px(6.)));
            }
            text = text.child(div().text_color(rgb(crate::racks::TEXT_TERTIARY)).text_ellipsis().overflow_hidden().child(pane_picker::PLACEHOLDER));
        }
        let field_pane = pane.to_owned();
        let field = div().id(gpui::ElementId::Name(format!("picker-field-{pane}").into())).relative().h(px(FIELD_H)).w(px(column)).px_3().flex().items_center().gap_2().rounded_md()
            .bg(rgb(crate::racks::SURFACE_CONTROL)).border_1().border_color(rgb(if keyed { crate::racks::ACCENT } else { crate::racks::LINE_DIVIDER })).cursor_text()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.picker_focus_field(&field_pane);
                cx.notify();
            }))
            .child(text)
            .child(div().flex_none().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(pane_picker::count(&picker.query, shown, total, &at_rest.name)))
            .child(recorded(pane, "picker-field", &self.controls));

        let list: gpui::AnyElement = if typing && hits.is_empty() {
            div().flex_1().min_h(px(0.)).pt(px(40.)).flex().flex_col().items_center().gap_1()
                .child(div().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(pane_picker::no_match(&picker.query)))
                .child(div().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(pane_picker::ESCAPE_HINT)).into_any_element()
        } else {
            let mut list = div().id(gpui::ElementId::Name(format!("picker-list-{pane}").into())).flex_1().min_h(px(0.)).overflow_y_scroll().flex().flex_col().pb_1();
            if typing {
                for (i, hit) in hits.iter().enumerate() {
                    list = list.child(self.picker_row(pane, hit, i == picker.selected, Lead::Tile, column, cx));
                }
            } else {
                let (groups, artifacts) = self.picker_list(pane);
                let plain = |item| Hit { item, score: 0., name_match: vec![], title_match: vec![] };
                let heading = |word: &'static str| div().flex_none().px(px(10.)).pt(px(8.)).pb(px(3.)).text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(word);
                list = list.child(heading("Wheel"));
                for item in self.picker_wheel() {
                    list = list.child(self.picker_row(pane, &plain(item), false, Lead::Tile, column, cx));
                }
                let bookmarks = self.picker_bookmarks(pane);
                if !bookmarks.is_empty() {
                    list = list.child(heading("Bookmarks"));
                }
                for item in bookmarks {
                    list = list.child(self.picker_row(pane, &plain(item), false, Lead::Tile, column, cx));
                }
                if !groups.is_empty() {
                    list = list.child(heading("Plugins"));
                }
                for group in groups {
                    let lead = if group.items.len() == 1 { Lead::Tile } else {
                        list = list.child(div().flex_none().h(px(ROW_H)).px(px(10.)).flex().items_center().gap_2()
                            .child(self.plugin_tile(group.icon.as_deref(), 18., 4.))
                            .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().text_ellipsis().overflow_hidden().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(group.title.clone()))
                            .child(div().flex_none().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(group.items.len().to_string())));
                        Lead::Indent
                    };
                    for item in group.items {
                        list = list.child(self.picker_row(pane, &plain(item), false, lead, column, cx));
                    }
                }
                if !artifacts.is_empty() {
                    list = list.child(heading("Artifacts"));
                }
                for item in artifacts {
                    list = list.child(self.picker_row(pane, &plain(item), false, Lead::Tile, column, cx));
                }
                if let Some(error) = self.picker_artifact_error(pane) {
                    let pid = pane.to_owned();
                    list = list.child(div().px(px(10.)).pt(px(8.)).flex().flex_col().gap_1().text_xs()
                        .child(div().text_color(rgb(crate::racks::STOPPED)).child(format!("Couldn’t list artifacts: {error}")))
                        .child(div().id(gpui::ElementId::Name(format!("picker-retry-{pane}").into())).w_auto().px_2().py_1().rounded_sm().bg(rgb(crate::racks::SELECT_NAVY)).text_color(rgb(crate::racks::TEXT_PRIMARY)).cursor_pointer().child("Try Again")
                            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.picker_relist(&pid);
                                cx.notify();
                            }))));
                }
            }
            list.into_any_element()
        };

        let mut hints = div().flex_none().h(px(26.)).w(px(column)).flex().justify_center().items_center().gap_4().overflow_hidden().whitespace_nowrap().border_t_1().border_color(rgb(crate::racks::LINE_HAIRLINE)).text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY));
        for (symbol, word) in pane_picker::HINTS {
            hints = hints.child(div().flex().gap_1().child(symbol).child(word));
        }
        let line_pane = pane.to_owned();
        let can_pick = self.server_has("pane_set_dir");
        let dir = div().id(gpui::ElementId::Name(format!("picker-dir-{pane}").into())).flex_none().w_full().flex().child(
            div().h(px(DIR_H)).w_full().px(px(MARGIN)).flex().items_center().gap(px(8.)).overflow_hidden().whitespace_nowrap()
                .bg(rgb(crate::racks::SURFACE_CONTROL)).border_b_1().border_color(rgb(crate::racks::LINE_HAIRLINE)).text_sm().when(can_pick, |line| line.cursor_pointer()
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.focus_pane(&line_pane);
                    this.pick_pane_folder(&line_pane);
                    cx.notify();
                })))
                .children(self.symbol("folder", 14., crate::racks::TEXT_SECONDARY))
                .child(div().min_w(px(0.)).text_ellipsis().overflow_hidden().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(crate::settings::tilde(&self.picker_dir(pane))))
                .child(div().flex_none().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child("▾"))
                .child(div().flex_1())
                .when_some(self.keymap.chords.get("change-pane-folder").filter(|_| can_pick), |line, chord| line.child(div().flex_none().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(chord.symbol())))
                .child(recorded(pane, "picker-dir", &self.controls)),
        );
        div().absolute().left_0().top(px(TITLE)).w(px(width)).h(px(height)).flex().flex_col().items_center().justify_center()
            .child(div().w(px(column)).h(px(tall)).relative().flex().flex_col().items_center().gap(px(GAP))
                .child(recorded(pane, "picker-column", &self.controls))
                .child(dir)
                .child(buttons)
                .child(field)
                .child(div().w(px(column)).flex_1().min_h(px(0.)).flex().flex_col().child(list))
                .child(hints))
            .child(recorded(pane, "picker-body", &self.controls))
    }

    /// A plugin's square: its manifest's Lucide icon on the control surface.
    pub(super) fn plugin_tile(&self, icon: Option<&str>, size: f32, radius: f32) -> gpui::Div {
        let glyph = size - 5.;
        let color = crate::racks::TEXT_PRIMARY;
        div().flex_none().size(px(size)).rounded(px(radius)).flex().items_center().justify_center().bg(rgb(crate::racks::SELECT_NAVY))
            .children(icon.and_then(|name| self.symbol(name, glyph, color)).or_else(|| self.symbol(PLUGIN_ICON, glyph, color)))
    }

    /// The square an item draws: a plugin pane its plugin's icon, everything else its pane's tile.
    pub(super) fn picker_tile(&self, item: &Item, size: f32, radius: f32, letters: f32, cx: &App) -> gpui::Div {
        if item.kind == Kind::Plugin {
            self.plugin_tile(item.icon.as_deref(), size, radius)
        } else {
            self.pane_tile(item.tile(), size, radius, letters, cx)
        }
    }

    /// One list row: the item's tile, the name with its matched letters in the accent colour,
    /// the title under it when it differs, the kind word at the right and ↩ on the selected row.
    fn picker_row(&self, pane: &str, hit: &Hit, selected: bool, lead: Lead, column: f32, cx: &mut Context<Client>) -> gpui::Stateful<gpui::Div> {
        let item: &Item = &hit.item;
        let lit = |text: &str, offsets: &[usize]| {
            let accent = HighlightStyle { color: Some(rgb(crate::racks::ACCENT).into()), ..Default::default() };
            StyledText::new(text.to_owned()).with_highlights(pane_picker::byte_ranges(text, offsets).into_iter().map(|r| (r, accent)).collect::<Vec<_>>())
        };
        let mut words = div().flex_1().min_w(px(0.)).flex().flex_col().overflow_hidden()
            .child(div().whitespace_nowrap().text_ellipsis().overflow_hidden().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(lit(&item.name, &hit.name_match)));
        if item.has_title() {
            words = words.child(div().text_xs().whitespace_nowrap().text_ellipsis().overflow_hidden().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(lit(&item.title, &hit.title_match)));
        }
        let (pid, open) = (pane.to_owned(), item.clone());
        div().id(gpui::ElementId::Name(format!("picker-row-{pane}-{}", item.id).into())).flex_none().min_h(px(ROW_H)).w_full().px(px(10.)).py(px(3.)).flex().items_center().gap_2().rounded_md().cursor_pointer()
            .border_1().border_color(rgb(if selected { crate::racks::ACCENT } else { crate::racks::SURFACE_SHEET }))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.focus_pane(&pid);
                this.picker_open(&pid, &open);
                cx.notify();
            }))
            .child(if lead == Lead::Tile { self.picker_tile(item, 18., 4., 6., cx) } else { div().flex_none().w(px(18.)) })
            .child(words)
            // While typing the right edge says what a match is; a narrow column gives the name that room.
            .children((!hit.name_match.is_empty() || !hit.title_match.is_empty() || !item.also.is_empty() && lead == Lead::Tile).then_some(()).filter(|_| column >= 240.).map(|_| {
                let what = item.also.strip_suffix(item.name.as_str()).map(str::trim).filter(|w| !w.is_empty()).unwrap_or(item.kind.word());
                div().flex_none().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(what.to_owned())
            }))
            .child(div().flex_none().w(px(12.)).text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(if selected { "↩" } else { "" }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_pane_caps_the_column_and_a_small_one_is_filled() {
        assert_eq!(column_size(1576., 1060.), (MAX_W, MAX_H));
        assert_eq!(column_size(400., 500.), (374., 474.));
        assert_eq!(column_size(10., 10.), (0., 0.));
    }
}
