//! Settings › General › New pane shortcuts: five slots, each opening a filtered list of every pane
//! type. The choice is the Mac app's own (`pane_picker::Shortcuts`).
use super::*;
use super::fields::FieldId;
use super::settings::{boxed, click, divider, titled};
use crate::pane_picker::{self, Item, Kind, Shortcuts, SHORTCUTS};
use gpui_component::input::Input;

/// The list under an open slot.
const LIST_H: f32 = 240.;

impl Client {
    /// Every pane type any folder listed so far offers, one row per id: Wheel's own, every plugin
    /// pane and every artifact.
    fn every_pane_type(&self) -> Vec<Item> {
        let mut packages: Vec<wheel_proto::PluginInfo> = vec![];
        let mut artifacts: Vec<wheel_proto::ArtifactInfo> = vec![];
        let mut dirs: Vec<&String> = self.plugin_packages.keys().chain(self.artifacts.keys()).collect();
        dirs.sort();
        dirs.dedup();
        for dir in dirs {
            packages.extend(self.plugin_packages.get(dir).into_iter().flatten().cloned());
            artifacts.extend(self.artifacts.get(dir).into_iter().flatten().cloned());
        }
        let (groups, mut listed) = pane_picker::listed(&packages, &artifacts);
        listed.dedup_by(|a, b| a.id == b.id);
        let builtins: Vec<(Item, bool)> = pane_picker::builtins(&self.agents).into_iter().map(|(i, _)| (i, true)).collect();
        pane_picker::every(&builtins, &groups, &listed).into_iter().filter(|i| i.kind != Kind::Settings).collect()
    }

    /// The five chosen ids, the defaults written out where the person has chosen none.
    fn shortcut_ids(&self) -> Vec<String> {
        let chosen = self.shortcuts.borrow().0.clone();
        if chosen.is_empty() {
            pane_picker::builtins(&self.agents).into_iter().take(SHORTCUTS).map(|(i, _)| i.id).collect()
        } else {
            chosen
        }
    }

    fn set_shortcut(&mut self, slot: usize, id: String) {
        let mut ids = self.shortcut_ids();
        match ids.get_mut(slot) {
            Some(held) => *held = id,
            None => ids.push(id),
        }
        self.shortcuts.borrow_mut().update(|s| *s = Shortcuts(ids));
        self.settings_edit = None;
    }

    /// The pane types the open slot's filter leaves, best first.
    fn shortcut_choices(&self) -> Vec<Item> {
        let items = self.every_pane_type();
        let query = self.shortcut_query.trim();
        if query.is_empty() { items } else { pane_picker::rank(&items, query).into_iter().map(|h| h.item).collect() }
    }

    pub(super) fn choose_first_shortcut(&mut self, slot: usize) {
        if let Some(item) = self.shortcut_choices().into_iter().next() {
            self.set_shortcut(slot, item.id);
        }
    }

    /// Open (or shut) slot `slot`'s list, asking for the lists of home and the shown space's folders.
    fn edit_shortcut(&mut self, slot: usize) {
        if self.settings_edit == Some(SettingsEdit::Shortcut(slot)) {
            self.settings_edit = None;
            return;
        }
        let mut dirs = vec!["~".to_owned()];
        if let Some(space) = self.space() {
            dirs.extend(space.shown().filter_map(|l| space.pane_dir(&l.id)).map(str::to_owned));
        }
        dirs.sort();
        dirs.dedup();
        if self.link == Link::Up {
            for dir in dirs {
                self.list_folder(dir);
            }
        }
        self.shortcut_query.clear();
        self.settings_edit = Some(SettingsEdit::Shortcut(slot));
    }

    pub(super) fn shortcuts_box(&self, cx: &mut Context<Self>) -> gpui::Div {
        let items = self.every_pane_type();
        let builtins = pane_picker::builtins(&self.agents);
        let tiles = pane_picker::shortcuts(&self.shortcuts.borrow(), &builtins, &items);
        let mut rows = div().flex().flex_col();
        for slot in 0..SHORTCUTS {
            if slot > 0 {
                rows = rows.child(divider());
            }
            let held = tiles.get(slot).map(|(item, _)| item);
            let open = self.settings_edit == Some(SettingsEdit::Shortcut(slot));
            rows = rows.child(div().id(("shortcut-slot", slot)).flex().items_center().gap_3().px_3().py_2().cursor_pointer()
                .child(div().w(px(28.)).text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(format!("⌘{}", slot + 1)))
                .children(held.map(|item| self.picker_tile(item, 18., 4., 6., cx)))
                .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(held.map_or("None", |i| i.name.as_str()).to_owned()))
                .children(self.symbol(if open { "chevron-up" } else { "chevron-down" }, 12., crate::racks::TEXT_SECONDARY))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.edit_shortcut(slot);
                    cx.notify();
                })));
            if let Some(field) = self.fields.get(&FieldId::ShortcutFilter).filter(|_| open) {
                let mut list = div().id("shortcut-list").flex().flex_col().max_h(px(LIST_H)).overflow_y_scroll();
                for item in self.shortcut_choices() {
                    let id = item.id.clone();
                    // A grouped pane says whose it is.
                    let what = item.also.strip_suffix(item.name.as_str()).map(str::trim).filter(|w| !w.is_empty()).unwrap_or(item.kind.word()).to_owned();
                    list = list.child(div().id(gpui::ElementId::Name(format!("shortcut-choice-{}", item.id).into())).flex().items_center().gap_2().px_3().py_1().cursor_pointer()
                        .child(self.picker_tile(&item, 16., 4., 6., cx))
                        .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(item.name.clone()))
                        .child(div().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(what))
                        .on_mouse_down(MouseButton::Left, click(cx, move |this| this.set_shortcut(slot, id.clone()))));
                }
                rows = rows.child(div().px_3().py_1().child(Input::new(&field.input))).child(list);
            }
        }
        if !self.shortcuts.borrow().0.is_empty() {
            rows = rows.child(divider()).child(div().flex().justify_end().px_3().py_2().child(div().id("shortcuts-reset").px_2().py(px(2.)).rounded_sm().cursor_pointer()
                .hover(|d| d.bg(rgb(super::settings::SELECTED))).tooltip(crate::tooltip::tip("Reset shortcuts"))
                .children(self.symbol("rotate-ccw", 12., crate::racks::TEXT_SECONDARY))
                .on_mouse_down(MouseButton::Left, click(cx, |this| {
                    this.shortcuts.borrow_mut().update(|s| *s = Shortcuts::default());
                    this.settings_edit = None;
                }))));
        }
        titled("New Pane Shortcuts", boxed(rows))
    }
}
