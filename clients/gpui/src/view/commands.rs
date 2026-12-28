//! The window's commands: which action each key runs, what each action does here,
//! the command palette's operations, the shortcut sheet and the confirmations a
//! close asks. The palette, a key and a check all run an action through `run_action`, so an
//! action has one procedure.
use gpui::rems;
use super::*;
use crate::{actions::{self, Action}, command_palette::{CommandPalette, Item, Mode, MoveSpace, OpenPane, OpenSpace, PaletteAction, Verb}, keymap::{KeyChord, Keymap}};
use gpui::Keystroke;
use wheel_proto::{Dir, StartKind};
use crate::browser::Press;
use crate::layout::picker_card;

/// Replacing a pane that runs nothing, asked only when it holds unsaved edits.
const REPLACE_QUESTION: &str = "Did you mean to replace this pane?";

/// A destructive step waiting on a yes: closing a pane or a space that runs something, or
/// replacing what a pane runs. The window shows it as a sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct Confirmation {
    pub title: String,
    pub message: String,
    pub button: String,
    pub run: Pending,
    /// The panes running something, with the line each reads.
    pub rows: Vec<(String, String)>,
    /// Where the popover points; none draws a centred sheet.
    pub anchor: Option<(f32, f32)>,
    /// Files panes whose unsaved edits the step drops; a Save button saves them, then runs it.
    pub save: Vec<String>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Pending {
    /// The pane pressed, which a mirror's source differs from.
    ReloadPane(String),
    ClosePane(String),
    CloseSpace(String),
    /// Close Other Spaces in Window: every space listed goes.
    CloseSpaces(Vec<String>),
    SetKind(String, NewPaneKind),
    StartAgent(String, String),
    /// Remove an installed built-in artifact: its folder and its entry go.
    RemoveBuiltin(String),
    /// Close a session: every space in it and every pane in those.
    CloseSession(String),
    /// Start an agent's conversation over (the composer's + menu).
    ClearChat(String),
    /// Move a pane to a folder; true once the person said yes to ending what it runs.
    MovePane(String, String, bool),
}

/// The requests the open palette has out, so their answers are told apart.
#[derive(Debug, Default)]
pub struct PaletteReqs {
    pub recent: Option<u64>,
    pub artifacts: Option<u64>,
    pub roots: Option<u64>,
    pub dirs: HashMap<u64, String>,
    /// A `pane_split` made for "Show Artifact": the new pane shows this artifact.
    pub artifact_after_split: HashMap<u64, ArtifactInfo>,
}

/// What a pane is called in the palette.
/// What the palette calls a pane: what its header shows, else its kind.
pub fn palette_name(leaf: &Leaf, browser: Option<&wheel_gpui_core::native::BrowserState>) -> String {
    if let Some(mirror) = &leaf.mirror {
        return mirror.title.clone();
    }
    if let Some(name) = leaf.name.as_ref().or(leaf.title.as_ref()) {
        return name.clone();
    }
    if let ("browser", Some(state)) = (leaf.kind.as_str(), browser) {
        return crate::browser::title(state);
    }
    match leaf.kind.as_str() {
        "empty" => crate::tray::NEW_PANE.into(),
        "terminal" => "Terminal".into(),
        "agent" => capitalized(leaf.agent.as_deref().unwrap_or("agent")),
        _ => leaf.label.clone(),
    }
}
pub(super) fn capitalized(word: &str) -> String {
    let mut c = word.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

impl Client {
    /// Every action there is now: the fixed ones and one per agent whose program was found.
    /// The shown space's `[[title.button]]` entries a press can run: (id, tip). An indicator, a
    /// hidden entry or one its state disabled is left out.
    pub fn title_button_rows(&self) -> Vec<(String, String)> {
        self.space_id.as_ref().and_then(|s| self.title_buttons.get(s)).into_iter().flatten()
            .filter(|b| !b.hidden && b.has_command && b.enabled).map(|b| (b.id.clone(), b.tip.clone())).collect()
    }
    pub fn all_actions(&self) -> Vec<Action> {
        let mut all = actions::fixed();
        let agents: Vec<(String, String)> = self.agents.iter().filter(|a| a.found).map(|a| (a.name.clone(), capitalized(&a.name))).collect();
        all.extend(actions::agent_actions(&agents));
        // Every space's views, so a binding for one holds in a space that lacks it (it does nothing there).
        let mut views: Vec<(String, String)> = self.views.values().flatten().map(|v| (super::modes::view_mode(v), v.title.clone())).collect();
        views.sort();
        views.dedup_by(|a, b| a.0 == b.0);
        all.extend(actions::view_actions(&views));
        all
    }
    /// Build the keymap again from the actions there are and the `keybind` setting.
    pub fn rebuild_keymap(&mut self) {
        let all = self.all_actions();
        let map = Keymap::new(&actions::defaults(&all), &self.keybind);
        if map != self.keymap {
            self.keymap = map;
            self.refresh_command_palette();
        }
    }
    /// The `keybind` setting arrived with a settings list.
    pub fn set_keybind(&mut self, value: &str) {
        if value != self.keybind {
            self.keybind = value.to_owned();
            self.rebuild_keymap();
        }
    }
    pub(super) fn focused_leaf(&self) -> Option<Leaf> {
        self.scene().0.into_iter().find(|p| Some(&p.leaf.id) == self.focus.current.as_ref()).map(|p| p.leaf)
    }
    fn many_panes(&self) -> bool {
        self.space().is_some_and(|s| leaves_of(&s.root).len() > 1)
    }
    /// Whether the action means anything now. The surfaces other parity beads own (settings,
    /// usage, the sidebar, the window modes, the agent pane's two views, renaming) are
    /// listed and unbound until those beads land.
    pub fn action_enabled(&self, id: &str) -> bool {
        self.enabled(id, false)
    }
    /// `routing` answers for the pane host's chord set: the keyboard may sit in a native pane by a
    /// click GPUI never saw, so a pane action counts as possible while the space has a pane; the
    /// pane itself is resolved when the key arrives.
    fn enabled(&self, id: &str, routing: bool) -> bool {
        let up = self.link == Link::Up;
        let drawn = |kind: &str| matches!(kind, "empty" | "terminal" | "web" | "browser" | "agent" | "plugin" | "files");
        let has_pane = || if routing { self.space().is_some_and(|s| leaves_of(&s.root).iter().any(|l| drawn(&l.kind))) } else { self.focused_leaf().is_some_and(|l| drawn(&l.kind)) };
        let spaces = || self.session_spaces().len();
        match id {
            "open-folder" | "new-window" | "command-palette" | "shortcuts" | "close-window" | "rename-window" => true,
            "new-space" | "new-session" => up,
            "close-pane" => if routing { self.space().is_some() } else { self.focused_leaf().is_some() },
            "close-space" => self.space().is_some(),
            "dictate" => self.dictation_target().is_some(),
            "split-right" | "split-down" | "pane-terminal" | "pane-browser" | "pane-artifact" => has_pane(),
            "focus-previous" | "focus-next" | "focus-left" | "focus-right" | "focus-up" | "focus-down"
            | "resize-left" | "resize-right" | "resize-up" | "resize-down" => self.many_panes(),
            "equalize-splits" => self.many_panes() && self.server_has("space_equalize"),
            "previous-space" | "next-space" => spaces() > 1,
            "last-space" => spaces() > 0,
            "settings" => true,
            "toggle-sidebar" | "usage" | "pin-on-top" => true,
            "processes" => self.space_id.is_some(),
            "zoom-pane" => self.zoom_enabled(),
            "change-pane-folder" => if routing { has_pane() } else { self.focused_leaf().is_some_and(|l| self.can_change_folder(&l.kind)) },
            "switch-view" => self.focused_leaf().is_some_and(|l| self.other_view(&l).is_some()),
            // Voice talks to another agent and the keyboard is in an agent pane (spike voice-away-mac, Moved).
            "voice-here" => self.focused_leaf().and_then(|l| l.agent).is_some_and(|a| self.voice_slot(&a) == crate::voice::Slot::Hidden),
            "reload-pane" => if routing { has_pane() } else { self.focused_leaf().is_some_and(|l| crate::pane_header::Control::Reload.applies(crate::pane_header::leaf_kind(&l)) && self.can_reload(&l)) },
            other if header_item(other).is_some() => {
                let Some(leaf) = self.focused_leaf() else { return false };
                let control = crate::pane_header::Control::ALL.into_iter().find(|c| crate::actions::header_actions(*c).contains(&other));
                let applies = control.map_or(other.starts_with("browser-") && leaf.kind == "browser", |c| c.applies(crate::pane_header::leaf_kind(&leaf)));
                let state = || self.browser_state(&leaf.id);
                applies && match other {
                    "pin-pane" => self.server_has("pane_pin"),
                    "browser-back" => state().is_some_and(|s| s.can_go_back),
                    "browser-forward" => state().is_some_and(|s| s.can_go_forward),
                    _ => true,
                }
            }
            other => {
                if let Some(n) = other.strip_prefix("space-").and_then(|n| n.parse::<usize>().ok()) {
                    return spaces() >= n;
                }
                if other.starts_with("pane-agent-") {
                    return has_pane();
                }
                if let Some(id) = other.strip_prefix("title-") {
                    return self.title_button_rows().iter().any(|(b, _)| b == id);
                }
                if let Some(mode) = other.strip_prefix("mode-") {
                    return self.mode_offered(mode);
                }
                if let Some(n) = other.strip_prefix("pin-").and_then(|n| n.parse::<usize>().ok()) {
                    return self.pinned_modes().len() >= n;
                }
                false
            }
        }
    }
    /// The chords that run an action now: what the pane host hands the GPUI view the keyboard for.
    pub fn sync_routed(&mut self) {
        let mut chords: Vec<String> = self.keymap.chords.iter().filter(|(id, _)| self.enabled(id, true)).map(|(_, c)| c.text()).collect();
        chords.sort();
        if chords != self.routed {
            self.native.call(serde_json::json!({"op": "keymap", "chords": chords}));
            self.routed = chords;
        }
    }
    /// Run the action `k` is bound to; false when the keymap leaves the key to the rest of the view.
    pub fn run_key(&mut self, k: &Keystroke, cx: &mut App) -> bool {
        let Some(chord) = KeyChord::from_keystroke(k) else { return false };
        let Some(id) = self.keymap.action(&chord).map(str::to_owned) else { return false };
        if !self.action_enabled(&id) {
            return false;
        }
        // A key that reached the GPUI view from a native pane (the pane host routed it) runs its
        // action and, unless the action moved the keyboard, gives the pane its keyboard back.
        let held = self.native.status()["held_before_key"].as_str().filter(|h| !h.is_empty()).map(str::to_owned);
        let before = (self.focus.current.clone(), self.space_id.clone());
        if id == "dictate" {
            self.talk_press(k);
        } else {
            self.run_action(&id, cx);
        }
        if let Some(held) = held
            && (self.focus.current.clone(), self.space_id.clone()) == before
            && !matches!(id.as_str(), "close-pane" | "close-space")
            && self.command_palette.is_none()
            && !self.shortcuts_open
            && self.confirmation.is_none()
        {
            self.native.focus(&held);
        }
        true
    }
    /// Run action `id` as the palette, a key or a check asks, and log it.
    pub fn run_action(&mut self, id: &str, cx: &mut App) {
        if !self.action_enabled(id) {
            self.note_action(format!("{id}: not run (unknown or not available now)"));
            return;
        }
        self.note_action(format!("{id}: run"));
        if self.switcher_open() {
            self.close_title_menu();
        }
        let focused = self.focus.current.clone();
        match id {
            "dictate" => self.toggle_dictation_here(),
            "open-folder" => {
                self.open_new_space_palette();
                self.command_palette_typed("~/");
            }
            "new-window" => self.new_window(cx),
            "new-session" => self.new_session_named(None),
            "new-space" => self.create_space_here(),
            "change-pane-folder" => {
                if let Some(pane) = focused {
                    self.pick_pane_folder(&pane);
                }
            }
            "close-pane" => {
                if let Some(pane) = focused {
                    self.ask_close_pane(&pane);
                }
            }
            "close-space" => {
                if let Some(space) = self.space_id.clone() {
                    self.ask_close_space(&space);
                }
            }
            "close-window" => self.request_close_window(),
            "rename-window" => self.begin_window_rename(),
            "toggle-sidebar" => self.toggle_sidebar(),
            "processes" => self.toggle_processes(),
            "pin-on-top" => self.set_pinned(!self.win.pinned),
            "usage" => self.toggle_usage(),
            "command-palette" => self.open_command_palette(Mode::Root),
            "shortcuts" => self.toggle_shortcuts(),
            "settings" => self.open_settings(),
            "split-right" | "split-down" => {
                if let Some(pane) = focused {
                    let dir = if id == "split-right" { Dir::Right } else { Dir::Down };
                    self.split_focusing(pane, dir);
                }
            }
            "focus-previous" | "focus-next" => self.cycle_focus(id == "focus-next"),
            "equalize-splits" => self.equalize_splits(),
            "zoom-pane" => {
                if let Some(pane) = focused {
                    self.toggle_zoom(&pane);
                }
            }
            "switch-view" => {
                if let Some(pane) = focused {
                    self.switch_view(&pane);
                }
            }
            "voice-here" => {
                if let Some((agent, pane)) = self.focused_leaf().and_then(|l| l.agent.clone().map(|a| (a, l.id))) {
                    self.open_voice(&agent, &pane);
                }
            }
            "pane-terminal" | "pane-browser" => {
                if let Some(pane) = focused {
                    self.ask_set_kind(&pane, if id == "pane-terminal" { NewPaneKind::Terminal } else { NewPaneKind::Browser });
                }
            }
            // The pane picker lists every artifact: the pane empties (asking first when that ends
            // what it runs) and its picker takes the keys.
            "pane-artifact" => {
                if let Some(pane) = focused {
                    self.ask_set_kind(&pane, NewPaneKind::Empty);
                    // An already empty pane whose field gave the keys back takes them again.
                    self.picker_focus_field(&pane);
                }
            }
            other if header_item(other).is_some() => {
                if let (Some(pane), Some(item)) = (focused, header_item(other)) {
                    self.run_header_menu(item, &pane);
                }
            }
            "previous-space" | "next-space" => self.cycle_space(if id == "next-space" { 1 } else { -1 }),
            "last-space" => self.show_space_at(self.session_spaces().len().saturating_sub(1)),
            other => {
                if let Some(dir) = other.strip_prefix("focus-").and_then(dir_named) {
                    self.move_focus(dir);
                } else if let Some(dir) = other.strip_prefix("resize-").and_then(dir_named) {
                    self.resize_focused(dir);
                } else if let Some(n) = other.strip_prefix("space-").and_then(|n| n.parse::<usize>().ok()) {
                    self.show_space_at(n - 1);
                } else if let Some(agent) = other.strip_prefix("pane-agent-") {
                    if let Some(pane) = focused {
                        self.ask_start_agent(&pane, agent);
                    }
                } else if let Some(id) = other.strip_prefix("title-") {
                    self.press_plugin(id);
                } else if let Some(mode) = other.strip_prefix("mode-") {
                    self.set_mode(mode);
                } else if let Some(n) = other.strip_prefix("pin-").and_then(|n| n.parse::<usize>().ok()) {
                    // The showing view's key returns to Spaces.
                    if let Some(mode) = self.pinned_modes().get(n - 1).cloned() {
                        self.set_mode(if self.win.mode == mode { "spaces" } else { &mode });
                    }
                }
            }
        }
    }
    /// Record an action, keeping the last 32, for a failing check to read.
    fn note_action(&mut self, what: String) {
        if self.actions_log.len() >= 32 {
            self.actions_log.remove(0);
        }
        self.actions_log.push(what);
    }

    // Panes

    /// ⌘[ and ⌘]: the pane before or after the focused one, wrapping.
    pub fn cycle_focus(&mut self, forward: bool) {
        let order: Vec<String> = self.scene().0.into_iter().map(|p| p.leaf.id).collect();
        if let Some(next) = self.focus.step(&order, forward) {
            self.jump_to(&next);
        }
    }
    /// ⌥⌘ and an arrow: the pane beside the focused one that way, as it is drawn: the nearest
    /// pane across the gap whose span overlaps the focused one's on the other axis.
    pub fn move_focus(&mut self, dir: Dir) {
        let leaves = self.scene().0;
        let Some(from) = leaves.iter().find(|p| Some(&p.leaf.id) == self.focus.current.as_ref()).map(|p| p.rect) else { return };
        let overlaps = |r: &Rect| match dir {
            Dir::Left | Dir::Right => r.y < from.y + from.h && from.y < r.y + r.h,
            Dir::Up | Dir::Down => r.x < from.x + from.w && from.x < r.x + r.w,
        };
        let distance = |r: &Rect| -> Option<f32> {
            let d = match dir {
                Dir::Left => from.x - (r.x + r.w),
                Dir::Right => r.x - (from.x + from.w),
                Dir::Up => from.y - (r.y + r.h),
                Dir::Down => r.y - (from.y + from.h),
            };
            (d >= 0.).then_some(d)
        };
        let next = leaves.iter().filter(|p| Some(&p.leaf.id) != self.focus.current.as_ref() && overlaps(&p.rect))
            .filter_map(|p| distance(&p.rect).map(|d| (d, p.leaf.id.clone())))
            .min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, id)| id);
        if let Some(next) = next {
            self.jump_to(&next);
        }
    }
    /// ⌃⌘ and an arrow: move the divider of the nearest split along that axis around the
    /// focused pane across that way by 5%.
    pub fn resize_focused(&mut self, dir: Dir) {
        let Some(pane) = self.focus.current.clone() else { return };
        let horizontal = matches!(dir, Dir::Left | Dir::Right);
        fn find(t: &Tree, pane: &str, horizontal: bool) -> Option<(String, f64)> {
            match t {
                Tree::Pane(_) => None,
                Tree::Split { id, horizontal: h, ratio, a, b } => {
                    let holds = |t: &Tree| leaves_of(t).iter().any(|l| l.id == pane);
                    let inner = if holds(a) { find(a, pane, horizontal) } else if holds(b) { find(b, pane, horizontal) } else { return None };
                    inner.or_else(|| (*h == horizontal).then(|| (id.clone(), *ratio)))
                }
            }
        }
        let Some((split, ratio)) = self.space().and_then(|s| find(&s.root, &pane, horizontal)) else { return };
        let step = if matches!(dir, Dir::Left | Dir::Up) { -0.05 } else { 0.05 };
        let Some(ratio) = wheel_gpui_core::layout::stepped_ratio(ratio, step) else { return };
        self.send(&ClientMsg::SplitRatio { req: None, split, ratio });
    }
    /// ⌃⌘=: give every pane along each split the same share, letting go of placed dividers.
    pub fn equalize_splits(&mut self) {
        if let Some(space) = self.space_id.clone() {
            self.send(&ClientMsg::SpaceEqualize { req: None, space });
        }
    }

    // Spaces

    /// ⇧⌘[ and ⇧⌘]: the space before or after the shown one in this session, wrapping.
    pub fn cycle_space(&mut self, step: isize) {
        let held: Vec<String> = self.session_spaces().iter().map(|s| s.id.clone()).collect();
        let Some(i) = held.iter().position(|s| Some(s) == self.space_id.as_ref()) else { return };
        if held.len() > 1 {
            let n = held.len() as isize;
            self.show_space_at((((i as isize + step) % n + n) % n) as usize);
        }
    }
    /// ⌘1 to ⌘9: the session's space at `index`.
    pub fn show_space_at(&mut self, index: usize) {
        if let Some(space) = self.session_spaces().get(index).map(|s| s.id.clone()) {
            self.select_space(&space);
        }
    }
    /// Show `space`, switching to the session holding it when another does. The session and the
    /// space change together, so no other space of that session is ever reported as shown.
    pub(super) fn show_space_anywhere(&mut self, space: &str) {
        match crate::windows::session_holding(&self.sessions, space).map(|s| s.id.clone()) {
            Some(home) if self.session_id.as_deref() != Some(home.as_str()) => {
                self.select_session_at(&home, Some(space));
            }
            _ => self.select_space(space),
        }
    }

    // Shortcut sheet

    /// ⌘/: show the shortcut sheet over the window, or hide it.
    pub fn toggle_shortcuts(&mut self) {
        self.shortcuts_open = !self.shortcuts_open;
        self.log(format!("shortcut sheet: {}", if self.shortcuts_open { "opened" } else { "closed" }));
        self.sync_overlay();
    }
    pub fn close_shortcuts(&mut self) {
        if self.shortcuts_open {
            self.shortcuts_open = false;
            self.log("shortcut sheet: closed".into());
            self.sync_overlay();
        }
    }
    /// The shortcut sheet's groups, with the key the keymap gives each action now.
    pub fn shortcut_sheet(&self) -> Vec<(&'static str, Vec<actions::ShortcutRow>)> {
        actions::shortcut_sheet(&self.all_actions(), &self.keymap)
    }

    // Asking first

    pub(super) fn confirm(&mut self, title: &str, message: String, button: String, run: Pending) {
        self.confirmation = Some(Confirmation { title: title.to_owned(), message, button, run, rows: vec![], anchor: None, save: vec![] });
        self.sync_overlay();
    }
    /// The sheet's answer: run the step on a yes, drop it either way.
    pub fn answer_confirmation(&mut self, yes: bool) {
        let Some(pending) = self.confirmation.take() else { return };
        self.sync_overlay();
        if yes {
            self.run_pending(pending.run);
        }
    }
    /// The sheet's Save: save every Files pane it names, then run the step once all have saved.
    pub fn answer_confirmation_save(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.confirmation.take_if(|c| !c.save.is_empty()) else { return };
        self.sync_overlay();
        self.files_save_then(pending.save, pending.run, cx);
    }
    pub fn leaf(&self, pane: &str) -> Option<Leaf> {
        self.spaces.iter().flat_map(|s| s.shown()).find(|l| l.id == pane).cloned()
    }
    /// The question replacing what a shell or an agent pane runs asks; any other pane asks
    /// `REPLACE_QUESTION`, only when it holds unsaved edits.
    fn ending_question(kind: &str) -> Option<&'static str> {
        match kind {
            "terminal" => Some("Kill this pane's shell?"),
            "agent" => Some("End this pane's agent?"),
            _ => None,
        }
    }
    /// Whether `leaf` can reload now: a browser reloads this client's own page; any other pane needs a wheeld that
    /// answers and has the op.
    pub(super) fn can_reload(&self, leaf: &Leaf) -> bool {
        leaf.kind == "browser" || self.link == Link::Up && self.server_has("pane_reload")
    }
    /// ⌘R: reload `pane`. A mirror reloads its source; a terminal with a command running asks first.
    pub fn ask_reload_pane(&mut self, pane: &str) {
        let Some(leaf) = self.leaf(pane) else { return };
        if !self.can_reload(&leaf) {
            return self.log(format!("pane {pane}: reload not available"));
        }
        let target = reload_target(&leaf).to_owned();
        self.log(format!("pane {pane}: reload {} {target}", leaf.kind));
        if leaf.kind == "terminal" {
            self.ask_ending(vec![target], "Did you mean to reload this pane?", "Reload Pane", Pending::ReloadPane(pane.to_owned()));
        } else {
            self.run_pending(Pending::ReloadPane(pane.to_owned()));
        }
    }
    /// Reload what `pane` shows. A browser loads this Mac's page again, a loading one too, and no other
    /// client's. Any other kind sends `pane_reload` for the source; a mirror's own page is drawn under its own
    /// id, which that message does not name, so it is reloaded here.
    fn reload_now(&mut self, pane: &str) {
        let Some(leaf) = self.leaf(pane) else { return };
        let target = reload_target(&leaf).to_owned();
        if leaf.kind == "browser" {
            // A mirror's source is pressed without `browser_press`, which would move the keyboard to it.
            if target != pane && self.browser_state(&target).is_some() {
                self.press(format!("browser {target} {:?}", Press::Reload));
                self.native.browser(&target, "reload", serde_json::json!({}));
            }
            if self.browser_state(pane).is_some() {
                self.browser_press(pane, Press::Reload);
            }
            return;
        }
        if target != pane {
            self.reload_shown(pane);
        }
        self.send_layout(|req| ClientMsg::PaneReload { req: Some(req), pane: target, set: Default::default(), unset: vec![] });
    }
    /// ⌘W: close `pane`, asking first when it is running something.
    pub fn ask_close_pane(&mut self, pane: &str) {
        if self.leaf(pane).is_none() {
            return;
        }
        self.ask_ending(vec![pane.to_owned()], "Did you mean to close this pane?", "Close Pane", Pending::ClosePane(pane.to_owned()));
    }
    /// ⌥⌘W and a tab's ×: close `space`, asking first when a pane of it is running something.
    pub fn ask_close_space(&mut self, id: &str) {
        let Some(space) = self.spaces.iter().find(|s| s.id == id) else { return };
        let panes = space.all().map(|l| l.id.clone()).collect();
        self.ask_ending(panes, "Did you mean to close this tab?", "Close Tab", Pending::CloseSpace(id.to_owned()));
    }
    /// Show a terminal or a browser in `pane`, asking first when that ends what it runs.
    pub fn ask_set_kind(&mut self, pane: &str, new: NewPaneKind) {
        let Some(leaf) = self.leaf(pane) else { return };
        let title = Self::ending_question(&leaf.kind).unwrap_or(REPLACE_QUESTION);
        let button = match new {
            NewPaneKind::Terminal => "Show Terminal",
            NewPaneKind::Browser => "Show Browser",
            NewPaneKind::Empty => "Empty Pane",
            NewPaneKind::Web => "Show Artifact",
            NewPaneKind::Plugin => "Show Plugin Pane",
            NewPaneKind::Files => "Show Files",
            NewPaneKind::Settings => "Show Settings",
        };
        self.ask_ending(vec![pane.to_owned()], title, button, Pending::SetKind(pane.to_owned(), new));
    }
    /// Start agent `agent` in `pane`, asking first when that ends what it runs.
    pub fn ask_start_agent(&mut self, pane: &str, agent: &str) {
        let Some(leaf) = self.leaf(pane) else { return };
        let run = Pending::StartAgent(pane.to_owned(), agent.to_owned());
        let title = Self::ending_question(&leaf.kind).unwrap_or(REPLACE_QUESTION);
        let name = capitalized(agent);
        self.ask_ending(vec![pane.to_owned()], title, &format!("Start {name}"), run);
    }
    /// Settings › Artifacts › Remove asks first: the folder goes, and with it any edit made there.
    pub fn ask_remove_builtin(&mut self, name: &str, edited: &[String]) {
        let message = if edited.is_empty() {
            "Its folder and its entry go. Panes showing it show nothing until it is installed again.".to_owned()
        } else {
            format!("Its folder goes, with your edits to {}.", edited.join(", "))
        };
        self.settings_confirmation = Some(Confirmation {
            title: format!("Remove “{name}”?"),
            message,
            button: "Remove".into(),
            run: Pending::RemoveBuiltin(name.to_owned()),
            rows: vec![],
            anchor: None,
            save: vec![],
        });
    }
    pub(super) fn run_pending(&mut self, run: Pending) {
        match run {
            Pending::ReloadPane(pane) => self.reload_now(&pane),
            Pending::ClosePane(pane) => self.send_layout(|req| ClientMsg::PaneClose { req: Some(req), pane, force: true }),
            Pending::CloseSpace(id) => self.send_layout(|req| ClientMsg::SpaceClose { req: Some(req), id, if_empty: false }),
            Pending::CloseSpaces(ids) => {
                for id in ids {
                    self.send_layout(|req| ClientMsg::SpaceClose { req: Some(req), id, if_empty: false });
                }
            }
            Pending::SetKind(pane, kind) => self.set_kind(&pane, kind),
            Pending::StartAgent(pane, agent) => self.send(&ClientMsg::PaneStart { req: None, pane, kind: StartKind::Agent, message: None, agent: Some(agent), model: None, permission_mode: None, sandbox: None, dir: None }),
            Pending::RemoveBuiltin(name) => self.remove_builtin(&name),
            Pending::CloseSession(session) => self.send_layout(|req| ClientMsg::SessionClose { req: Some(req), session }),
            Pending::ClearChat(agent) => self.clear_chat(&agent),
            Pending::MovePane(pane, dir, force) => {
                let empty = self.leaf(&pane).is_some_and(|l| l.kind == "empty");
                // An empty pane keeps the older op, so it works on a wheeld without `pane_change_dir`.
                self.send_layout(|req| if empty { ClientMsg::PaneSetDir { req: Some(req), pane, dir } } else { ClientMsg::PaneChangeDir { req: Some(req), pane, dir, force } });
            }
        }
    }

    // The command palette

    pub fn open_command_palette(&mut self, mode: Mode) {
        if self.command_palette.is_some() {
            return;
        }
        self.folder_target = None;
        let mut palette = CommandPalette::new(mode);
        palette.set_finder(self.endpoint.server() == crate::daemon::LOCAL);
        self.command_palette = Some(palette);
        self.palette_scroll = gpui::ScrollHandle::new();
        self.menu = None;
        self.refresh_command_palette();
        self.ask_recent_dirs();
        self.ask_palette_artifacts();
        if mode == Mode::NewSpace {
            self.ask_roots();
        }
        self.sync_overlay();
    }
    /// A pane menu's Move to Space…: the palette in move mode for `pane`, in place of any open one.
    pub fn open_move_palette(&mut self, pane: &str) {
        let Some(leaf) = self.leaf(pane) else { return };
        let palette = CommandPalette::moving(pane, &palette_name(&leaf, self.browsers.get(&leaf.id)));
        self.close_command_palette();
        self.folder_target = None;
        self.command_palette = Some(palette);
        self.palette_scroll = gpui::ScrollHandle::new();
        self.menu = None;
        self.refresh_command_palette();
        self.sync_overlay();
    }
    pub fn close_command_palette(&mut self) {
        if self.command_palette.take().is_none() {
            return;
        }
        // Pending directory replies belong to this opening of the picker.
        self.palette_reqs.roots = None;
        self.palette_reqs.dirs.clear();
        self.sync_overlay();
    }
    /// The `+` and ⌘T: the palette in New Space mode, switching one already open into it.
    pub(super) fn open_new_space_palette(&mut self) {
        match &self.command_palette {
            None => self.open_command_palette(Mode::NewSpace),
            Some(p) if p.mode != Mode::NewSpace => self.enter_new_space_mode(),
            _ => {}
        }
    }
    fn enter_new_space_mode(&mut self) {
        if let Some(p) = &mut self.command_palette {
            p.enter_new_space();
        }
        self.ask_roots();
    }
    pub(super) fn req(&mut self) -> u64 {
        let req = self.next_req;
        self.next_req += 1;
        req
    }
    fn ask_recent_dirs(&mut self) {
        if self.link != Link::Up {
            return;
        }
        let req = self.req();
        self.palette_reqs.recent = Some(req);
        self.send(&ClientMsg::DirRecent { req: Some(req) });
    }
    fn ask_palette_artifacts(&mut self) {
        self.palette_artifacts.clear();
        let (true, Some(space)) = (self.link == Link::Up, self.space_id.clone()) else { return };
        let req = self.req();
        self.palette_reqs.artifacts = Some(req);
        self.send(&ClientMsg::ArtifactLs { req: Some(req), space: Some(space), pane: self.focus.current.clone(), dir: None });
    }
    fn ask_roots(&mut self) {
        if self.link != Link::Up || self.palette_reqs.roots.is_some() {
            return;
        }
        let req = self.req();
        self.palette_reqs.roots = Some(req);
        self.send(&ClientMsg::DirRoots { req: Some(req) });
    }
    fn ask_dir_list(&mut self, path: Option<String>) {
        let (Some(path), true) = (path, self.link == Link::Up) else { return };
        if self.palette_reqs.dirs.values().any(|pending| *pending == path) {
            return;
        }
        let req = self.req();
        self.palette_reqs.dirs.insert(req, path.clone());
        // Keep a separator after a folder name that ends in whitespace, which dir_list trims.
        let path = if path.ends_with(char::is_whitespace) { format!("{path}/") } else { path };
        self.send(&ClientMsg::DirList { req: Some(req), path });
    }
    /// A reply to one of the palette's requests. Returns false when `req` is none of its.
    pub fn on_palette_reply(&mut self, message: &ServerMsg) -> bool {
        match message {
            ServerMsg::DirRecent { req, dirs } if self.palette_reqs.recent == Some(*req) => {
                self.recent_dirs = dirs.clone();
                self.refresh_command_palette();
            }
            ServerMsg::Artifacts { req, artifacts, .. } if self.palette_reqs.artifacts == Some(*req) => {
                self.palette_artifacts = artifacts.clone();
                self.refresh_command_palette();
            }
            ServerMsg::DirRoots { req, roots } if self.palette_reqs.roots == Some(*req) => {
                let roots = roots.clone();
                if let Some(p) = &mut self.command_palette {
                    p.set_roots(roots.clone());
                }
                for root in roots {
                    self.ask_dir_list(Some(root));
                }
            }
            ServerMsg::DirList { req, path, dirs, error } if self.palette_reqs.dirs.contains_key(req) => {
                let requested = self.palette_reqs.dirs.remove(req).unwrap_or_default();
                if let Some(p) = &mut self.command_palette {
                    p.listed(&requested, crate::command_palette::Listing { path: path.clone(), dirs: dirs.clone(), error: error.clone() });
                }
            }
            ServerMsg::Created { req, id, .. } if self.palette_reqs.artifact_after_split.contains_key(req) => {
                let info = self.palette_reqs.artifact_after_split.remove(req).unwrap();
                self.send(&ClientMsg::PaneSetKind { files: None, home: None, req: None, pane: id.clone(), kind: NewPaneKind::Web, artifact: Some(info.name), scope: Some(info.scope), url: None, plugin: None });
                self.focus_once_placed(id);
            }
            _ => return false,
        }
        true
    }
    /// List the palette again from the layout, the recent directories and the actions as they are now.
    pub fn refresh_command_palette(&mut self) {
        if self.command_palette.is_none() {
            return;
        }
        let spaces: Vec<OpenSpace> = self.spaces.iter().map(|s| OpenSpace { id: s.id.clone(), name: s.name.clone() }).collect();
        let sidebar: Vec<&String> = self.sessions.iter().flat_map(|session| &session.spaces).collect();
        let browsers = &self.browsers;
        let session_of = |space: &str| self.sessions.iter().find(|session| session.spaces.iter().any(|id| id == space)).map(|session| session.name.clone()).unwrap_or_default();
        let mut panes: Vec<OpenPane> = self.spaces.iter().flat_map(|s| {
            let (session_name, here, order) = (session_of(&s.id), self.space_id.as_deref() == Some(s.id.as_str()), sidebar.iter().position(|id| **id == s.id).unwrap_or(usize::MAX));
            leaves_of(&s.root).into_iter().map(move |l| OpenPane { id: l.id.clone(), space: s.id.clone(), space_name: s.name.clone(), session_name: session_name.clone(), here, order, name: palette_name(l, browsers.get(&l.id)) })
        }).collect();
        panes.sort_by_key(|p| (!p.here, p.order));
        let actions: Vec<PaletteAction> = self.all_actions().into_iter().chain(actions::title_button_actions(&self.title_button_rows()))
            .filter(|a| self.action_enabled(&a.id))
            .map(|a| PaletteAction { shortcut: self.keymap.symbol(&a.id), id: a.id, title: a.title })
            .collect();
        let (artifacts, recents) = (self.palette_artifacts.clone(), self.recent_dirs.clone());
        // Move mode lists every space of every session in their order, but the one holding the pane.
        let home = self.command_palette.as_ref().and_then(|p| p.moving_pane()).and_then(|(pane, _)| self.space_holding(pane)).map(|s| s.id.clone());
        let moves: Vec<MoveSpace> = self.sessions.iter().flat_map(|session| session.spaces.iter().filter_map(|id| self.spaces.iter().find(|s| &s.id == id)).map(|s| MoveSpace { id: s.id.clone(), name: s.name.clone(), session: session.name.clone() }))
            .filter(|s| home.as_deref() != Some(s.id.as_str())).collect();
        if let Some(p) = &mut self.command_palette {
            p.list(spaces, panes, artifacts, recents, actions);
            p.list_moves(moves);
        }
    }
    /// A key typed while the palette is open. Returns false when it is closed.
    pub fn command_palette_key(&mut self, key: &str, cx: &mut App) -> bool {
        let Some(palette) = &mut self.command_palette else { return false };
        match key {
            "escape" => {
                // The pane folder picker has no search behind it to go back to.
                if palette.is_staged() && !palette.for_pane {
                    palette.leave_stage();
                } else {
                    self.close_command_palette();
                }
            }
            "up" | "down" => {
                palette.move_by(if key == "up" { -1 } else { 1 });
                self.palette_scroll.scroll_to_item(palette.selected);
            }
            "enter" => self.command_palette_run(cx),
            "tab" => {
                let before = palette.browsed_parent();
                palette.tab();
                self.palette_scroll.scroll_to_item(palette.selected);
                let after = palette.browsed_parent();
                if after != before {
                    self.ask_dir_list(after);
                }
            }
            // Backspace in an empty search leaves the stage; the input takes every other edit.
            "backspace" if palette.is_staged() && !palette.for_pane => palette.leave_stage(),
            _ => {}
        }
        true
    }
    pub fn command_palette_typed(&mut self, text: &str) {
        let Some(palette) = &mut self.command_palette else { return };
        let before = palette.browsed_parent();
        if palette.query != text {
            palette.type_text(text);
            self.palette_scroll.scroll_to_item(0);
        }
        let after = palette.browsed_parent();
        let needs_roots = palette.is_browsing() && after.is_none();
        if after != before {
            self.ask_dir_list(after);
        }
        if needs_roots {
            self.ask_roots();
        }
    }
    pub fn command_palette_select(&mut self, index: usize) {
        if let Some(p) = &mut self.command_palette {
            p.select(index);
        }
    }
    /// Run the selected row, or enter it when browsing folders.
    pub fn command_palette_run(&mut self, cx: &mut App) {
        let Some(item) = self.command_palette.as_ref().and_then(|p| p.selected_item().cloned()) else {
            self.open_browsed_folder();
            return;
        };
        if let Item::Folder { path, .. } = &item
            && let Some(palette) = &mut self.command_palette
            && palette.is_browsing()
        {
            palette.browse_folder(path);
            self.palette_scroll.scroll_to_item(0);
            let parent = palette.browsed_parent();
            self.ask_dir_list(parent);
            return;
        }
        // These keep the palette open: one changes its mode, one its stage, the other only explains.
        match &item {
            Item::Category(category) => return self.command_palette_typed(&category.prefix()),
            Item::OpenFolder => return self.run_action("open-folder", cx),
            Item::NewSpaceMode => return self.enter_new_space_mode(),
            Item::Verb(verb) => {
                if let Some(p) = &mut self.command_palette {
                    p.enter(*verb);
                }
                return;
            }
            Item::Missing { .. } => return,
            _ => {}
        }
        let moving = self.command_palette.as_ref().and_then(|p| p.moving_pane()).map(|(pane, _)| pane.to_owned());
        self.close_command_palette();
        self.note_action(format!("palette: run {} {}", item.kind(), item.id()));
        match item {
            Item::MoveTo { id: space, .. } => {
                let Some(pane) = moving else { return };
                self.log(format!("pane {pane}: move to the end of space {space}"));
                self.send_layout(|req| ClientMsg::PaneMove { req: Some(req), pane, to: wheel_proto::MoveTarget::End { space } });
            }
            Item::MoveNewSpace => {
                let Some(pane) = moving else { return };
                self.log(format!("pane {pane}: move to a new space"));
                self.send_layout(|req| ClientMsg::PaneMove { req: Some(req), pane, to: wheel_proto::MoveTarget::NewSpace { name: None, focus: false } });
            }
            Item::Action { id, .. } => self.run_action(&id, cx),
            Item::Space { id, .. } => self.show_space_anywhere(&id),
            Item::Pane { id, space, .. } => {
                self.show_space_anywhere(&space);
                self.jump_to(&id);
            }
            Item::Artifact { scope, name, .. } => {
                let Some(info) = self.palette_artifacts.iter().find(|a| a.scope == scope && a.name == name).cloned() else { return };
                let Some(pane) = self.focus.current.clone() else { return };
                let req = self.req();
                self.palette_reqs.artifact_after_split.insert(req, info);
                let split = ClientMsg::PaneSplit { req: Some(req), pane, dir: Some(Dir::Right), focus: false, site: None };
                self.unzoom_for(&split);
                self.send(&split);
            }
            Item::Recent { dir } | Item::Folder { path: dir } => self.create_space(&dir),
            Item::Target { verb: Verb::CloseSpace, id, .. } => self.ask_close_space(&id),
            Item::Target { verb: Verb::ClosePane, id, .. } => self.ask_close_pane(&id),
            Item::Target { .. } | Item::Category(_) | Item::OpenFolder | Item::NewSpaceMode | Item::Verb(_) | Item::Missing { .. } => {}
        }
    }
    pub(super) fn open_browsed_folder(&mut self) {
        let Some(palette) = &self.command_palette else { return };
        let Some(path) = palette.folder_to_open().map(str::to_owned) else { return };
        self.close_command_palette();
        self.create_space(&path);
    }
    /// The native panel reads this Mac's filesystem.
    fn choose_in_finder(&mut self, cx: &mut App) {
        if self.endpoint.server() != crate::daemon::LOCAL || self.hidden {
            return;
        }
        let chosen = crate::appkit::dialogs::choose_folder();
        let id = self.window_id.clone();
        cx.spawn(async move |cx| {
            let Ok(path) = chosen.await else { return };
            let Some(window) = cx.update(|_| crate::window_handle(&id)) else { return };
            let _ = window.update(cx, |client, _, cx| {
                if client.endpoint.server() == crate::daemon::LOCAL {
                    client.close_command_palette();
                    client.create_space(&path);
                    cx.notify();
                }
            });
        })
        .detach();
    }
    /// Make a space for `dir` in the session shown, and show it.
    pub fn create_space(&mut self, dir: &str) {
        if let Some(pane) = self.folder_target.take() {
            // Asks only when the pane runs something (`ask_ending`).
            let title = self.leaf(&pane).and_then(|l| Self::ending_question(&l.kind)).unwrap_or(REPLACE_QUESTION);
            let run = Pending::MovePane(pane.clone(), dir.to_owned(), false);
            self.ask_ending(vec![pane], title, "Move Pane", run);
            return;
        }
        self.create_space_in(Some(dir));
    }
    /// Whether a pane of `kind` has a folder wheeld can change.
    fn can_change_folder(&self, kind: &str) -> bool {
        match kind {
            "empty" => self.server_has("pane_set_dir"),
            "terminal" | "web" | "browser" | "agent" | "plugin" | "files" => self.server_has("pane_change_dir"),
            _ => false,
        }
    }
    /// Open the folder picker to choose pane `pane`'s folder.
    pub fn pick_pane_folder(&mut self, pane: &str) {
        if !self.leaf(pane).is_some_and(|l| self.can_change_folder(&l.kind)) {
            return;
        }
        self.open_new_space_palette();
        self.folder_target = Some(pane.to_owned());
        if let Some(p) = &mut self.command_palette {
            p.for_pane = true;
        }
        self.sync_overlay();
    }
    /// Before a frame draws: where the pane folder picker's card goes. A picker whose pane this
    /// frame does not draw closes.
    pub(super) fn place_picker_card(&mut self, layers: &[Layer]) {
        let target = self.command_palette.as_ref().filter(|p| p.for_pane).and(self.folder_target.as_deref());
        let Some(target) = target else {
            self.picker_card = None;
            return;
        };
        let Some(rect) = layers.iter().flat_map(|l| l.leaves.iter()).find(|p| p.leaf.id == target).map(|p| p.rect) else {
            self.picker_card = None;
            self.close_command_palette();
            return;
        };
        let (w, h) = self.win.viewport;
        let card = picker_card(rect, TITLE, w, h);
        if self.picker_card.as_ref().is_none_or(|c| c.0 != target) {
            wheel_gpui_core::applog::info(wheel_gpui_core::applog::area::UI, &format!("folder picker: card in pane={target} rect={},{},{},{}", card.x, card.y, card.w, card.h));
        }
        self.picker_card = Some((target.to_owned(), rect, card));
    }
    /// Make a space where the focused pane is, or in home when no pane is focused or it holds no
    /// directory, and show it.
    pub fn create_space_here(&mut self) {
        let dir = self.focused_dir();
        self.create_space_in(dir.as_deref());
    }
    pub(super) fn create_space_in(&mut self, dir: Option<&str>) {
        self.send(&ClientMsg::SpaceCreate { req: None, cwd: dir.map(str::to_owned), name: None, focus: true, pane: None, session: self.session_id.clone() });
    }
    /// While a popover or sheet is open, the native views take no press and the GPUI view takes the
    /// keyboard. Its card calls `holes` to be seen over them.
    pub(super) fn sync_overlay(&mut self) {
        // The pane folder picker covers only its pane (`place_picker_card`), so it cuts no window
        // overlay: GPUI takes the keyboard from the pane.
        let in_pane = self.command_palette.as_ref().is_some_and(|p| p.for_pane);
        let open = self.name_edit.is_some() || (self.command_palette.is_some() && !in_pane) || self.shortcuts_open || self.confirmation.is_some() || self.pairing.open || self.procs.open.is_some() || self.conversations.open.is_some() || self.pane_info.is_some() || self.usage_open || self.title_menu.is_some();
        // While one is open the native views take no press, so a press off its card reaches its
        // backdrop. Each card cuts only itself out of them (`holes`).
        self.native.shield(open);
        if open {
            self.native.focus("");
        } else {
            if in_pane {
                self.native.focus("");
            } else if let Some(pane) = self.focus.current.clone() {
                self.native.focus(if self.native_panes.contains(&pane) { &pane } else { "" });
            }
        }
    }
    /// A key while an overlay other than the palette is open: the sheet takes Esc and its own key,
    /// the confirmation Return and Esc. Returns whether the key was taken.
    pub fn overlay_key(&mut self, key: &str) -> bool {
        if self.confirmation.is_some() {
            match key {
                "enter" => self.answer_confirmation(true),
                "escape" => self.answer_confirmation(false),
                _ => {}
            }
            return true;
        }
        if self.shortcuts_open {
            if key == "escape" {
                self.close_shortcuts();
            }
            return true;
        }
        false
    }
}

pub(super) fn dir_named(name: &str) -> Option<Dir> {
    match name {
        "left" => Some(Dir::Left),
        "right" => Some(Dir::Right),
        "up" => Some(Dir::Up),
        "down" => Some(Dir::Down),
        _ => None,
    }
}

/// The command palette over the window: the window dims, and a search field above the matching
/// rows sits near its top (CommandPaletteView.swift). As a pane's folder picker (`pane`, its rect
/// and the card's) only that pane dims, under its title, and the card sits on it.
pub fn command_palette_overlay(palette: &CommandPalette, pane: Option<(Rect, Rect)>, field: gpui::AnyElement, scroll: &gpui::ScrollHandle, host: &str, width: f32, height: f32, cx: &mut Context<Client>) -> gpui::Div {
    let card_w = pane.map_or_else(|| 560f32.min(width - 32.), |(_, card)| card.w);
    let max_h = pane.map_or_else(|| (height - 64.).max(100.), |(_, card)| card.h);
    let mut card = div().w(px(card_w)).max_h(px(max_h)).when_some(pane, |d, (_, card)| d.h(px(card.h)).occlude().on_any_mouse_down(|_, _, cx| cx.stop_propagation())).flex().flex_col().rounded(px(PICKER_RADIUS)).bg(rgb(crate::racks::SURFACE_SHEET)).border_1().border_color(rgb(crate::racks::LINE_DIVIDER))
        .text_color(rgb(crate::racks::TEXT_PRIMARY)).overflow_hidden()
        .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(div().h(px(40.)).px_3().flex().items_center().gap_2().border_b_1().border_color(rgb(crate::racks::LINE_HAIRLINE))
            .child(div().text_color(rgb(crate::racks::TEXT_TERTIARY)).child("⌕"))
            .children(palette.moving_pane().map(|(_, name)| div().flex_none().px(px(7.)).py(px(2.)).rounded_md().bg(rgb(crate::racks::SURFACE_SELECTED)).text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).whitespace_nowrap().child(format!("Move “{name}” to"))))
            .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().child(field)));
    card = card.child(super::holes::hole(PICKER_RADIUS));
    if palette.is_browsing() {
        let mut controls = div().px_3().py_2().flex().flex_wrap().items_center().gap_2()
            .border_b_1().border_color(rgb(crate::racks::LINE_HAIRLINE));
        if let Some(parent) = palette.up_folder() {
            controls = controls.child(div().px_2().flex_none().rounded_md().cursor_pointer().bg(rgb(crate::racks::SURFACE_RAISED)).child("↑ Up")
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    this.command_palette_typed(&parent);
                    cx.stop_propagation();
                    cx.notify();
                })));
        }
        let status = match (palette.browsed_parent(), palette.browsed_listing()) {
            (None, _) => "Choose a folder or enter an absolute path",
            (_, None) => "Loading folders…",
            (_, Some(listing)) => palette.folder_to_open().unwrap_or(&listing.path),
        };
        controls = controls.child(div().flex_1().min_w(px(if pane.is_some() { 120. } else { 0. })).text_xs().overflow_hidden().whitespace_nowrap().text_ellipsis()
            .text_color(rgb(crate::racks::TEXT_SECONDARY)).child(status.to_owned()));
        controls = controls.child(div().flex_none().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(host.to_owned()));
        if palette.folder_to_open().is_some() {
            controls = controls.child(div().px_2().flex_none().rounded_md().cursor_pointer().bg(rgb(crate::racks::SELECT_NAVY)).child("Open Folder  ⌘↵")
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.open_browsed_folder();
                    cx.stop_propagation();
                    cx.notify();
                })));
        }
        if palette.finder {
            controls = controls.child(div().px_2().flex_none().rounded_md().cursor_pointer()
                .bg(rgb(crate::racks::SURFACE_RAISED)).child("Choose in Finder…")
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.choose_in_finder(cx);
                    cx.stop_propagation();
                })));
        }
        card = card.child(controls);
    }
    let rows = palette.visible_rows();
    if rows.is_empty() {
        let status = if !palette.is_browsing() && palette.query.trim().is_empty() && palette.verb.is_none() {
            "↓ Browse  ·  ? Categories".to_owned()
        } else if palette.folder_to_open().is_some() {
            "No subfolders".to_owned()
        } else if palette.browsed_parent().is_some() {
            String::new()
        } else {
            format!("Nothing matches “{}”", palette.query)
        };
        if !status.is_empty() {
            card = card.child(div().min_h(px(60.)).flex().items_center().justify_center().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(status));
        }
    } else {
        let mut list = div().id("command-palette-rows").overflow_y_scroll().track_scroll(scroll).min_h_0().map(|d| if pane.is_some() { d.flex_1() } else { d.max_h(px(320.)) }).flex().flex_col().p_1();
        for (index, row) in rows.iter().enumerate() {
            // A session's heading sits in its first row's child, so the list scrolls to a row by its index.
            let heading = palette.heading(index).map(|session| div().h(px(24.)).flex_none().px_2().pt(px(6.)).flex().items_center().text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(session.to_owned()));
            let selected = index == palette.selected;
            let detail = row.item.detail();
            let mut r = div().h(px(28.)).flex_none().px_2().rounded_md().cursor_pointer().flex().items_center().gap_2()
                .bg(rgb(if selected { crate::racks::SELECT_NAVY } else { crate::racks::SURFACE_SHEET }))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    this.command_palette_select(index);
                    this.command_palette_run(cx);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(div().w(px(18.)).flex_none().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(icon(&row.item)))
                .child(div().overflow_hidden().whitespace_nowrap().child(palette.row_title(&row.item)));
            if !detail.is_empty() {
                r = r.child(div().flex_1().min_w_0()).child(div().min_w_0().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(detail));
            }
            if palette.is_browsing() && matches!(row.item, Item::Folder { .. }) {
                r = r.child(div().ml_auto().text_color(rgb(crate::racks::TEXT_TERTIARY)).child("›"));
            }
            list = list.child(div().flex_none().flex().flex_col().children(heading).child(r));
        }
        card = card.child(list);
    }
    let close = cx.listener(|this: &mut Client, _: &gpui::MouseDownEvent, _, cx| {
        this.close_command_palette();
        cx.stop_propagation();
        cx.notify();
    });
    let Some((rect, at)) = pane else {
        return div().absolute().left_0().top_0().w(px(width)).h(px(height)).bg(rgba(crate::racks::SCRIM_RGBA)).child(super::holes::scrim()).flex().justify_center().items_start().pt(px(48.))
            .on_mouse_down(MouseButton::Left, close)
            .child(card);
    };
    // Only the pane dims, and the whole window takes the press: no control under it keeps one.
    div().absolute().left_0().top_0().w(px(width)).h(px(height)).occlude().on_any_mouse_down(close)
        .child(div().absolute().left(px(rect.x)).top(px(rect.y + TITLE)).w(px(rect.w)).h(px((rect.h - TITLE).max(0.))).bg(rgba(crate::racks::SCRIM_RGBA)))
        .child(div().absolute().left(px(at.x)).top(px(at.y)).child(card))
}
/// A glyph per row kind.
fn icon(item: &Item) -> &'static str {
    match item {
        Item::Category(_) => "›",
        Item::Action { .. } => "⌘",
        Item::Space { .. } => "▦",
        Item::NewSpaceMode | Item::Recent { .. } => "+",
        Item::Pane { .. } => "▥",
        Item::Artifact { .. } => "▤",
        Item::OpenFolder | Item::Folder { .. } => "▭",
        Item::Verb(_) => "›",
        Item::Target { .. } => "✕",
        Item::Missing { .. } => "⚠",
        Item::MoveTo { .. } => "▦",
        Item::MoveNewSpace => "+",
    }
}

/// The shortcut sheet (⌘/) over the window: every action that has keys, by group, each with the
/// key the keymap gives it now, in three columns: Panes, Spaces, then Windows over Agent.
pub fn shortcut_sheet_overlay(groups: &[(&'static str, Vec<actions::ShortcutRow>)], width: f32, height: f32, cx: &mut Context<Client>) -> gpui::Div {
    let group_view = |group: &(&'static str, Vec<actions::ShortcutRow>)| {
        let mut g = div().flex().flex_col().gap(px(2.)).child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(rgb(crate::racks::TEXT_SECONDARY)).child(group.0));
        for row in &group.1 {
            g = g.child(div().flex().justify_between().gap_2().py(px(1.))
                .child(div().overflow_hidden().whitespace_nowrap().child(row.title.clone()))
                .child(div().font_family("Menlo").text_color(rgb(crate::racks::TEXT_SECONDARY)).child(row.keys.clone())));
        }
        g
    };
    let mut columns = div().flex().items_start().gap(px(24.)).p_3();
    for column in [vec![0usize], vec![1], vec![2, 3]] {
        let mut col = div().flex_1().flex().flex_col().gap(px(14.));
        for index in column {
            if let Some(group) = groups.get(index) {
                col = col.child(group_view(group));
            }
        }
        columns = columns.child(col);
    }
    let card = div().w(px(820f32.min(width - 32.))).max_h(px(520f32.min(height - 32.))).flex().flex_col().rounded_md().bg(rgb(crate::racks::SURFACE_SHEET)).border_1().border_color(rgb(crate::racks::LINE_DIVIDER))
        .text_color(rgb(crate::racks::TEXT_PRIMARY)).overflow_hidden()
        .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(super::holes::hole(6.))
        .child(div().p_3().font_weight(FontWeight::SEMIBOLD).border_b_1().border_color(rgb(crate::racks::LINE_HAIRLINE)).child("Keyboard Shortcuts"))
        .child(div().id("shortcut-sheet").overflow_y_scroll().flex_1().min_h_0().child(columns));
    div().absolute().left_0().top_0().w(px(width)).h(px(height)).bg(rgba(crate::racks::SCRIM_RGBA)).child(super::holes::scrim()).flex().justify_center().items_center()
        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
            this.close_shortcuts();
            cx.stop_propagation();
            cx.notify();
        }))
        .child(card)
}

/// The popover's point, its tip `at` points from the popover's left edge.
fn caret(at: f32) -> impl IntoElement {
    gpui::canvas(|_, _, _| (), |bounds, _, window, _| {
        let o = bounds.origin;
        let mut path = gpui::PathBuilder::fill();
        path.move_to(gpui::point(o.x, o.y + px(7.)));
        path.line_to(gpui::point(o.x + px(7.), o.y));
        path.line_to(gpui::point(o.x + px(14.), o.y + px(7.)));
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, rgb(crate::racks::SURFACE_SHEET));
            super::holes::add(crate::layout::Rect { x: o.x.as_f32(), y: o.y.as_f32(), w: bounds.size.width.as_f32(), h: bounds.size.height.as_f32() }, 0.);
        }
    })
    .w(px(14.))
    .h(px(7.))
    .ml(px(at - 7.))
}

/// A confirmation, as a popover at its anchor or a centred sheet: the question, what happens or
/// what runs, and Cancel beside the step's button.
pub fn confirmation_overlay(c: &Confirmation, marks: Vec<Option<gpui::Div>>, width: f32, height: f32, answer: fn(&mut Client, bool), cx: &mut Context<Client>) -> gpui::Div {
    use crate::racks;
    let button = |label: String, yes: bool, cx: &mut Context<Client>| {
        div().flex_1().h(px(28.)).flex().items_center().justify_center().rounded_full().cursor_pointer().font_weight(FontWeight::MEDIUM).bg(rgb(racks::SURFACE_CONTROL))
            .text_color(rgb(if yes { racks::STOPPED } else { racks::TEXT_PRIMARY }))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                answer(this, yes);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(label)
    };
    let w = 300f32.min(width - 32.);
    let mut card = div().w(px(w)).flex().flex_col().gap(px(8.)).p(px(14.)).rounded(px(14.)).bg(rgb(racks::SURFACE_SHEET)).border_1().border_color(rgb(racks::LINE_DIVIDER)).shadow_lg().text_size(rems(13. / 16.)).text_color(rgb(racks::TEXT_PRIMARY))
        .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
        .child(super::holes::hole(14.))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(c.title.clone()));
    if !c.message.is_empty() {
        card = card.child(div().text_xs().text_color(rgb(racks::TEXT_SECONDARY)).child(c.message.clone()));
    }
    // The rows scroll, so many running panes never push the buttons out of the window.
    let mut list = div().id("close-rows").flex().flex_col().gap(px(8.)).max_h(px((height - 160.).max(48.))).overflow_y_scroll();
    for ((pane, line), mark) in c.rows.iter().zip(marks.into_iter().chain(std::iter::repeat_with(|| None))) {
        let pane = pane.clone();
        list = list.child(div().flex_none().h(px(20.)).flex().items_center().gap(px(6.)).cursor_pointer().text_color(rgb(racks::TEXT_SECONDARY))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                this.show_running(&pane);
                cx.stop_propagation();
                cx.notify();
            }))
            .children(mark)
            .child(div().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(line.clone()))
            .child(div().flex_none().size(px(14.)).rounded_full().flex().items_center().justify_center().bg(rgb(racks::TEXT_SECONDARY)).text_size(rems(10. / 16.)).font_weight(FontWeight::BOLD).text_color(rgb(racks::SURFACE_SHEET)).child("→")));
    }
    if !c.rows.is_empty() {
        card = card.child(list);
    }
    let save = (!c.save.is_empty()).then(|| div().flex_1().h(px(28.)).flex().items_center().justify_center().rounded_full().cursor_pointer().font_weight(FontWeight::MEDIUM).bg(rgb(racks::SURFACE_CONTROL)).text_color(rgb(racks::TEXT_PRIMARY))
        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
            this.answer_confirmation_save(cx);
            cx.stop_propagation();
            cx.notify();
        }))
        .child("Save"));
    card = card.child(div().flex().gap(px(8.)).mt(px(4.)).child(button("Cancel".into(), false, cx)).child(button(c.button.clone(), true, cx)).children(save));
    let backdrop = div().absolute().left_0().top_0().w(px(width)).h(px(height));
    match c.anchor {
        // A popover under what was pressed, kept inside the window; a press outside cancels.
        Some((x, y)) => {
            let rows = c.rows.len() as f32;
            let high = 104. + rows * 28.;
            backdrop.on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                answer(this, false);
                cx.stop_propagation();
                cx.notify();
            }))
            .child({
                let left = (x - w / 2.).clamp(8., (width - w - 8.).max(8.));
                div().absolute().left(px(left)).top(px((y - 4.).min((height - high).max(8.)))).flex().flex_col()
                    .child(caret((x - left).clamp(20., w - 20.)))
                    .child(card)
            })
        }
        None => backdrop.bg(rgba(racks::SCRIM_RGBA)).child(super::holes::scrim()).flex().justify_center().items_center()
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(card),
    }
}

/// The pane menu item a header control's action runs on the focused pane, for the actions
/// `run_action` does not run itself.
fn header_item(action: &str) -> Option<&'static str> {
    Some(match action {
        "duplicate-pane" => "duplicate",
        "pin-pane" => "pin",
        "pop-out-pane" => "pop",
        "background-pane" => "background",
        "copy-pane-image" => "screenshot",
        "record-pane" => "record",
        "pane-info" => "info",
        "reload-pane" => "reload",
        "browser-back" => "browser:back",
        "browser-forward" => "browser:forward",
        "browser-home" => "browser:home",
        _ => return None,
    })
}

/// The pane a reload of `leaf` is for: a mirror's source, else itself.
fn reload_target(leaf: &Leaf) -> &str {
    leaf.mirror.as_ref().map_or(&leaf.id, |m| &m.source)
}

#[cfg(test)]
mod palette_name_tests {
    use super::*;

    #[test]
    fn a_mirror_reloads_its_source() {
        let mut leaf = Leaf { id: "p2".into(), kind: "web".into(), label: "p2".into(), term: None, url: None, scope: None, agent: None, harness: None, name: None, title: None, status: None, visited: vec![], mirror: None, quiet: false, pinned: false, program: None, files: None, page: None };
        assert_eq!(reload_target(&leaf), "p2");
        leaf.mirror = Some(crate::layout::Mirror { source: "p1".into(), title: "a · web".into() });
        assert_eq!(reload_target(&leaf), "p1");
    }

    #[test]
    fn a_pane_is_called_what_its_header_shows() {
        let mut leaf = Leaf { id: "p1".into(), kind: "agent".into(), label: "p1".into(), term: None, url: None, scope: None, agent: Some("w20".into()), harness: None, name: None, title: None, status: None, visited: vec![], mirror: None, quiet: false, pinned: false, program: None, files: None, page: None };
        assert_eq!(palette_name(&leaf, None), "W20");
        leaf.title = Some("Fix search".into());
        assert_eq!(palette_name(&leaf, None), "Fix search");
        leaf.name = Some("Pane search".into());
        assert_eq!(palette_name(&leaf, None), "Pane search");
    }
}
