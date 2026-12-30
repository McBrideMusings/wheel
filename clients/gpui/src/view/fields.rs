//! The client's one-line text fields: the browser's address, the space, window and session names,
//! the command palette's, conversations' and settings' searches, the
//! processes filter, an empty pane's picker search and a setting's value. Each is a gpui-component `InputState`, as the composer
//! is, so each has a caret, a selection, ⌘C, ⌘X, ⌘V, ⌘A and undo. The client keeps each field's
//! text where it kept it before (`Rename.draft`, `CommandPalette.query`, …): an edit in the input
//! copies into it, and a text the client sets (a debug route, a reset) goes into the input on the
//! next frame. A field's own key handler keeps Return, Escape, Up, Down and Tab.
use super::*;
use crate::settings::{Field as SettingField, Topic};
use gpui_component::input::{Input, InputEvent, InputState};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FieldId {
    Address(String),
    FilesPath(String),
    SpaceName,
    WindowName,
    CommandSearch,
    SwitcherFilter,
    ConversationSearch,
    ProcessFilter,
    SidebarFilter,
    PickerSearch(String),
    SettingsSearch(Topic),
    SettingsFilter,
    SettingValue(SettingField),
    PresetName(Topic),
    ShortcutFilter,
    HostAddress,
}

impl FieldId {
    pub(super) fn is_settings(&self) -> bool {
        matches!(self, Self::SettingsFilter | Self::SettingsSearch(_) | Self::SettingValue(_) | Self::PresetName(_) | Self::ShortcutFilter | Self::HostAddress)
    }
}

/// Whether `k` edits a field's text: typed text, Backspace and Delete, the caret's moves, and
/// ⌘A, ⌘C, ⌘V, ⌘X and ⌘Z. Return, Escape, Up, Down and Tab are the field's own.
pub fn edits_text(k: &gpui::Keystroke) -> bool {
    let m = &k.modifiers;
    if m.control || m.function && !matches!(k.key.as_str(), "left" | "right" | "home" | "end" | "delete") {
        return false;
    }
    if m.platform {
        return matches!(k.key.as_str(), "a" | "c" | "v" | "x" | "z" | "left" | "right" | "backspace");
    }
    !matches!(k.key.as_str(), "enter" | "escape" | "up" | "down" | "tab")
}

/// An open field's input, the placeholder it shows, and the last text the input and the client
/// agreed on.
pub(super) struct Field {
    pub(super) input: gpui::Entity<InputState>,
    placeholder: String,
    synced: String,
    /// The input heard that it got the focus, which is what starts its caret blinking.
    #[cfg(test)]
    pub(super) heard_focus: bool,
}

impl Client {
    /// Each field open now with the text the client holds for it and its placeholder; the first
    /// holds the keyboard.
    pub(super) fn open_fields(&self) -> Vec<(FieldId, String, String)> {
        let mut open = Vec::new();
        if let Some(edit) = &self.name_edit {
            let placeholder = match edit.target {
                _ => self.space().map(|s| s.name.clone()).unwrap_or_else(|| "Window name".into()),
            };
            open.push((FieldId::WindowName, edit.draft.clone(), placeholder));
        }
        if let Some(p) = &self.command_palette {
            open.push((FieldId::CommandSearch, p.query.clone(), p.placeholder().to_string()));
        }
        if self.switcher_open() {
            open.push((FieldId::SwitcherFilter, self.switcher.filter.clone(), super::switcher::PLACEHOLDER.to_owned()));
        }
        if self.procs.open.is_some() {
            open.push((FieldId::ProcessFilter, self.procs.filter.clone(), "Filter".into()));
        }
        if let Some(p) = &self.conversations.open {
            open.push((FieldId::ConversationSearch, p.query.clone(), "Search conversations".into()));
        }
        if let Some(r) = &self.rename {
            open.push((FieldId::SpaceName, r.draft.clone(), String::new()));
        }
        if let Some(f) = self.win.sidebar_filter.as_ref().filter(|f| f.typing && self.sidebar_shown()) {
            open.push((FieldId::SidebarFilter, f.query.clone(), "Filter".into()));
        }
        if let Some((pane, draft)) = &self.address_edit {
            open.push((FieldId::Address(pane.clone()), draft.clone(), crate::browser::PLACEHOLDER.into()));
        }
        if let Some((pane, draft)) = &self.files.path_edit {
            open.push((FieldId::FilesPath(pane.clone()), draft.clone(), "Folder on this machine".into()));
        }
        // Last, and only while nothing over the panes reads keys: every field above takes them first.
        if !self.paused() && !self.grid_off() && !self.typing_elsewhere() && self.menu.is_none() && self.pane_menu.is_none()
            && let Some(pane) = self.focus.current.as_ref()
            && let Some(picker) = self.pane_pickers.get(pane).filter(|p| p.field_focused)
        {
            open.push((FieldId::PickerSearch(pane.clone()), picker.query.clone(), crate::pane_picker::PLACEHOLDER.into()));
        }
        open
    }

    pub(super) fn settings_fields(&self) -> Vec<(FieldId, String, String)> {
        let mut open = Vec::new();
        match &self.settings_edit {
            Some(SettingsEdit::Field(f)) => open.push((FieldId::SettingValue(f.clone()), self.settings.text(f), String::new())),
            Some(SettingsEdit::Search(t)) => open.push((FieldId::SettingsSearch(*t), self.settings.page(*t).query.clone(), "Search section".into())),
            Some(SettingsEdit::PresetName(t)) => open.push((FieldId::PresetName(*t), self.preset_name.clone(), "New preset name".into())),
            Some(SettingsEdit::Shortcut(_)) => open.push((FieldId::ShortcutFilter, self.shortcut_query.clone(), crate::pane_picker::PLACEHOLDER.into())),
            Some(SettingsEdit::Filter | SettingsEdit::HostAddress) | None => {}
        }
        let host = (self.settings.tab == crate::settings::Tab::Connections && self.settings_query.is_empty())
            .then(|| (FieldId::HostAddress, self.add_host.draft.clone(), self.add_host_placeholder().to_owned()));
        let search = (FieldId::SettingsFilter, self.settings_query.clone(), "Search Settings".to_owned());
        // The first field takes the keyboard: the search's while it is being typed in.
        if self.settings_edit == Some(SettingsEdit::Filter) {
            open.push(search);
            open.extend(host);
        } else {
            open.extend(host);
            open.push(search);
        }
        open
    }

    /// The input `id` changed to `text`: the client's copy follows, with what typing did before.
    fn field_edited(&mut self, id: &FieldId, text: String) {
        match id {
            FieldId::Address(pane) => {
                if let Some((_, draft)) = self.address_edit.as_mut().filter(|(p, _)| p == pane) {
                    *draft = text.replace(['\n', '\r'], "");
                }
            }
            FieldId::FilesPath(pane) => {
                if let Some((_, draft)) = self.files.path_edit.as_mut().filter(|(p, _)| p == pane) {
                    *draft = text.replace(['\n', '\r'], "");
                }
            }
            FieldId::SpaceName => {
                if let Some(r) = self.rename.as_mut() {
                    r.draft = text;
                }
            }
            FieldId::WindowName => {
                if let Some(e) = self.name_edit.as_mut() {
                    e.draft = text;
                }
            }
            FieldId::CommandSearch => self.command_palette_typed(&text),
            FieldId::SwitcherFilter => self.switcher_typed(&text),
            FieldId::ConversationSearch => {
                let Some(p) = self.conversations.open.as_mut() else { return };
                p.query = text.replace(['\n', '\r'], " ");
                if !p.query.is_empty() {
                    self.more_conversations();
                }
            }
            FieldId::ProcessFilter => self.procs.filter = text,
            FieldId::SidebarFilter => self.filter_sidebar(text),
            FieldId::PickerSearch(pane) => {
                if let Some(picker) = self.pane_pickers.get_mut(pane) {
                    picker.type_text(&text);
                }
            }
            FieldId::SettingsFilter => {
                self.settings_query = text;
                self.settings_edit = Some(SettingsEdit::Filter);
                self.scroll_settings_to_top();
            }
            FieldId::SettingsSearch(topic) => self.settings.page_mut(*topic).query = text,
            FieldId::PresetName(_) => self.preset_name = text,
            FieldId::ShortcutFilter => self.shortcut_query = text,
            FieldId::HostAddress => self.add_host.draft = text.replace(['\n', '\r'], ""),
            FieldId::SettingValue(field) => {
                self.settings.type_text(field, &text);
                self.ask_homes(field);
            }
        }
    }

    /// Make an input for each field that opened, drop those of fields that closed, and give each
    /// the client's text when the client changed it (a debug route, a reset): its text differs
    /// from the last text the input and the client agreed on. Typing never makes them differ, so
    /// the input's own text is never overwritten by a copy its change has not reached yet. Runs
    /// each frame, before anything draws a field.
    pub(super) fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_field_group(self.open_fields(), false, window, cx);
    }

    pub(super) fn sync_settings_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_field_group(self.settings_fields(), true, window, cx);
    }

    fn sync_field_group(&mut self, open: Vec<(FieldId, String, String)>, settings: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut closed = false;
        self.fields.retain(|id, _| {
            let settings_field = id.is_settings();
            let keep = settings_field != settings || open.iter().any(|(o, _, _)| o == id);
            closed |= !keep;
            keep
        });
        // The last field over the panes closed with GPUI still holding the keyboard: a web pane
        // gets it back. A click that already moved it elsewhere is left alone.
        if closed && !settings && open.is_empty() && self.native.keyboard().root
            && let Some(pane) = self.focus.current.as_ref().filter(|p| self.native_panes.contains(p))
        {
            self.native.focus(pane);
        }
        for (id, text, placeholder) in open {
            let (input, shown, synced) = match self.fields.get(&id) {
                Some(f) => (f.input.clone(), f.placeholder.clone(), f.synced.clone()),
                None => {
                    let input = cx.new(|cx| InputState::new(window, cx));
                    let field = id.clone();
                    cx.subscribe_in(&input, window, move |this: &mut Self, input, event: &InputEvent, _, cx| {
                        #[cfg(test)]
                        if let InputEvent::Focus = event
                            && let Some(f) = this.fields.get_mut(&field)
                        {
                            f.heard_focus = true;
                        }
                        if let InputEvent::Change = event {
                            let value = input.read(cx).value().to_string();
                            if let Some(f) = this.fields.get_mut(&field) {
                                f.synced = value.clone();
                            }
                            this.field_edited(&field, value);
                            cx.notify();
                        }
                    })
                    .detach();
                    // A web page or terminal view holding the keyboard would keep it, and the
                    // field's ⌘A and ⌘V with it.
                    if !settings {
                        self.native.focus("");
                    }
                    (input, String::new(), String::new())
                }
            };
            if shown != placeholder {
                input.update(cx, |state, cx| state.set_placeholder(placeholder.clone(), window, cx));
            }
            let pushed = text != synced;
            #[cfg(test)]
            let heard_focus = self.fields.get(&id).is_some_and(|f| f.heard_focus);
            self.fields.insert(id, Field { input: input.clone(), placeholder, synced: text.clone(), #[cfg(test)] heard_focus });
            if pushed && input.read(cx).value() != text.as_str() {
                // `set_value` leaves the caret after the text and keeps it out of the undo history,
                // so ⌘Z never takes back the name or address the field opened with.
                input.update(cx, |state, cx| state.set_value(text, window, cx));
            }
        }
    }

    /// Each open field and the text the client holds for it, keyboard holder first, for `/state`.
    pub fn fields_json(&self) -> serde_json::Value {
        serde_json::Value::Array(self.open_fields().into_iter().chain((self.settings_open || self.settings_pane_input().is_some()).then(|| self.settings_fields()).into_iter().flatten()).map(|(id, text, _)| serde_json::json!({"field": format!("{id:?}"), "text": text})).collect())
    }

    /// The input of the field that holds the keyboard, when a field is open.
    pub fn keyboard_field(&self) -> Option<gpui::Entity<InputState>> {
        self.open_fields().first().and_then(|(id, _, _)| self.fields.get(id)).map(|f| f.input.clone())
    }

    /// Whether a field is open: its input takes the keys that edit text (`edits_text`).
    pub fn typing_in_field(&self) -> bool {
        !self.open_fields().is_empty()
    }

    /// Copy `input`'s text into the client before a key is handled, when its change event has not
    /// arrived yet: keys sent in a row reach the client ahead of the events, so Return would
    /// otherwise commit the text from before the letters typed just ahead of it.
    pub fn catch_up_field(&mut self, input: &gpui::Entity<InputState>, cx: &App) {
        let value = input.read(cx).value().to_string();
        let Some((id, f)) = self.fields.iter_mut().find(|(_, f)| &f.input == input) else { return };
        if f.synced == value {
            return;
        }
        f.synced = value.clone();
        let id = id.clone();
        self.field_edited(&id, value);
    }

    /// Whether `input` is one of the fields' inputs.
    pub fn is_field_input(&self, input: &gpui::Entity<InputState>) -> bool {
        self.fields.values().any(|f| &f.input == input)
    }

    /// Field `id` drawn as its input; `text` alone on the frame before `sync_fields` made it.
    pub(super) fn field_element(&self, id: &FieldId, text: &str) -> gpui::AnyElement {
        match self.fields.get(id) {
            Some(f) => Input::new(&f.input).appearance(false).p_0().into_any_element(),
            None => div().child(text.to_owned()).into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> gpui::Keystroke {
        gpui::Keystroke::parse(s).unwrap()
    }

    #[test]
    fn the_input_takes_editing_keys_and_the_field_keeps_its_own() {
        for k in ["a", "shift-a", "space", "backspace", "delete", "left", "right", "alt-left", "cmd-v", "cmd-c", "cmd-x", "cmd-a", "cmd-z", "cmd-backspace"] {
            assert!(edits_text(&key(k)), "{k} edits text");
        }
        for k in ["enter", "escape", "up", "down", "tab", "cmd-w", "cmd-k", "ctrl-c", "cmd-enter"] {
            assert!(!edits_text(&key(k)), "{k} is the field's or the window's");
        }
    }
}
