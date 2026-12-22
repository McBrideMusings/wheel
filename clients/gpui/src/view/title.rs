//! The title row and the bottom row as drawn and driven: in Spaces and Agents mode the host/space
//! pill with its switcher, the session tab pill with the focused pane's ⋯ menu, and the eye, the ⌘
//! and the + (ADR-0060); along
//! the bottom edge the connection badge and the usage strip, whose gauge opens the
//! Usage window over the grid.
use super::*;
use super::settings::{SELECTED, BOX, DIM, LINE, PANEL, TEXT, button, click};
use crate::racks;
use crate::strip::{self, Item};
use gpui::{Image, TextRun, relative};
use serde_json::{Value, json};
use std::sync::Arc;
use wheel_proto::{TitleSide, UsageAccount, UsageAgent, UsageMeterLevel};

/// The bottom row's height: the 28 pt row with 4 pt of ground over and under it.
pub const BOTTOM: f32 = 36.0;
/// The row's own height; it starts 4 pt under the grid.
const ROW_H: f32 = 28.0;
/// The text size of every entry in the row.
const ROW_TEXT: f32 = 11.0;
/// The fixed square cell of each item at the row's left (layout D).
const GLYPH_CELL: f32 = 24.0;
/// The connection marks: up to [`STACK_MARKS`] and a `+N`. They sit a cell apart like flex items and
/// overlap only when more of them than [`STACK_BUDGET`] holds are shown.
const STACK_MARKS: usize = 5;
const STACK_PAD: f32 = 3.0;
const MARK_D: f32 = GLYPH_CELL - 4.;
const MORE_W: f32 = 22.0;
const STACK_BUDGET: f32 = 100.0;
const CARD_BG: u32 = crate::racks::SURFACE_SHEET;
const ORANGE: u32 = crate::racks::NEEDS_YOU;
const BADGE_RED: u32 = crate::racks::STOPPED;
const MENU_W: f32 = 240.0;
const MENU_ROW_H: f32 = 24.0;
const USAGE_W: f32 = 540.0;
const USAGE_H: f32 = 520.0;

/// A menu open under a title-row button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleMenu {
    Session,
    Mode,
    /// The title's own menu: Rename Space… and Rename Window….
    Title,
    /// The host/space pill's menu, drawn and driven by `switcher.rs`.
    Switcher,
    /// Every agent on every connected wheeld, the ones needing the person first.
    Agents,
}

/// One row of a title menu.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuRow {
    pub id: String,
    /// An SF Symbol before the title (the views' list).
    pub icon: Option<String>,
    /// Dim words at the row's right end (`default`, `pinned`).
    pub detail: Option<String>,
    pub title: String,
    pub enabled: bool,
    pub checked: bool,
    /// A separator above this row.
    pub divided: bool,
    /// A server's heading, drawn with its mark (symbol, colour name; no colour while the server
    /// is down) and never pressed.
    pub heading: Option<(String, Option<String>)>,
    /// An agent card's mark at its right (`wheel-chat` `card_mark`).
    pub mark: Option<wheel_chat::CardMark>,
    /// An agent card's last message, under its subtitle.
    pub note: Option<String>,
    /// The kind of work `note` says the agent is doing right now; none when it is its own reply.
    pub note_phase: Option<wheel_gpui_core::running::Phase>,
}

/// The agents' popover: its width, a heading's height, a card's, a card's with a last message, and
/// the room between cards.
const AGENTS_W: f32 = 320.0;
const AGENT_HEADING_H: f32 = 22.0;
const AGENT_CARD_H: f32 = 52.0;
const AGENT_NOTE_H: f32 = 26.0;
const AGENT_GAP: f32 = 6.0;
// The list stops at 60% of the window and never grows past 640, so a tall window does not stretch it.
const AGENTS_MAX_FRACTION: f32 = 0.6;
const AGENTS_MAX_H: f32 = 640.0;
// Proximity: a heading sits closer to its cards (4) than the cards sit to each other (6), and a group
// ends 18 (three card gaps) before the next heading, so a heading binds down and groups read apart.
const AGENT_HEADING_GAP: f32 = 4.0;
const AGENT_GROUP_GAP: f32 = 18.0;

/// The agent list as a menu: a heading per state (`wheel_chat::agent_groups`), then a card per
/// agent whose `icon` is the harness it runs and `detail` its space and machine. `note` is what a
/// working agent is doing, as its wheeld's status says.
pub fn agent_rows(list: &[wheel_gpui_core::agent_list::ServerAgent], groups: &[crate::directory::Group]) -> Vec<MenuRow> {
    let row = |id: String, title: String| MenuRow { note: None, note_phase: None, mark: None, id, title, enabled: false, checked: false, divided: false, heading: None, icon: None, detail: None };
    if list.is_empty() {
        return vec![row("no-agents".into(), "No agents".into())];
    }
    let key = |a: &wheel_gpui_core::agent_list::ServerAgent| format!("agent:{}:{}", a.server, a.row.pane);
    let entries = list.iter().map(|a| wheel_chat::AgentEntry {
        id: key(a),
        title: a.row.label().to_owned(),
        space: a.row.space_name.clone(),
        machine: if groups.len() > 1 { super::sidebar::host_name(groups, &a.server) } else { String::new() },
        state: wheel_chat::CardState::ALL[a.row.rank()],
    }).collect();
    wheel_chat::agent_groups(entries).into_iter().flat_map(|group| {
        let heading = MenuRow { heading: Some((String::new(), None)), ..row(format!("heading:{}", group.heading), group.heading.clone()) };
        let cards = group.cards.into_iter().filter_map(|card| {
            let a = list.iter().find(|a| key(a) == card.id)?;
            Some(MenuRow {
                enabled: true,
                icon: Some(a.row.harness.clone()),
                detail: Some(card.subtitle),
                mark: Some(wheel_chat::card_mark(wheel_chat::CardState::ALL[a.row.rank()])),
                note: a.row.note().map(|(words, _)| words),
                note_phase: a.row.note().and_then(|(_, phase)| phase),
                ..row(card.id, card.title)
            })
        });
        std::iter::once(heading).chain(cards).collect::<Vec<_>>()
    }).collect()
}

/// What the window shows, for the session menu's rows: its server, session, link and sessions.
pub struct Shown<'a> {
    pub server: &'a str,
    pub session: Option<&'a str>,
    pub up: bool,
    pub sessions: &'a [Session],
}

/// The session menu's rows (SessionMenu.swift). With one server: its sessions, New Session,
/// Rename Session…, Close Session…, then Add Remote Host…. With more, each server's heading and
/// sessions (`session:<server>:<id>`, disabled while it is down), a New Session row per server,
/// Rename and Close for the session shown, then Add Remote Host….
pub fn session_rows(groups: &[crate::directory::Group], shown: &Shown) -> Vec<MenuRow> {
    let row = |id: String, title: String, enabled: bool, checked: bool, divided: bool| MenuRow { note: None, note_phase: None, mark: None, id, title, enabled, checked, divided, heading: None, icon: None, detail: None };
    let mut rows = vec![];
    if groups.len() <= 1 {
        rows.extend(shown.sessions.iter().map(|s| row(format!("session:{}", s.id), s.name.clone(), true, Some(s.id.as_str()) == shown.session, false)));
        rows.push(row("new-session".into(), "New Session".into(), shown.up, false, true));
    } else {
        for g in groups {
            let own = g.key == shown.server;
            let up = if own { shown.up } else { g.up };
            rows.push(MenuRow { note: None, note_phase: None, mark: None, id: format!("server:{}", g.key), title: g.name.clone(), enabled: false, checked: false, divided: !rows.is_empty(), heading: Some((g.icon().to_owned(), g.color.clone().filter(|_| up))), icon: None, detail: None });
            let sessions: Vec<(String, String)> = if own { shown.sessions.iter().map(|s| (s.id.clone(), s.name.clone())).collect() } else { g.sessions.clone() };
            rows.extend(sessions.into_iter().map(|(id, name)| row(format!("session:{}:{id}", g.key), name, up, own && Some(id.as_str()) == shown.session, false)));
        }
        for (i, g) in groups.iter().enumerate() {
            let up = if g.key == shown.server { shown.up } else { g.up };
            rows.push(row(format!("new-session:{}", g.key), format!("New Session on {}", g.name), up, false, i == 0));
        }
    }
    rows.push(row("rename-session".into(), "Rename Session…".into(), shown.session.is_some() && shown.up, false, false));
    rows.push(row("close-session".into(), "Close Session…".into(), shown.session.is_some(), false, false));
    rows.push(row("add-server".into(), "Add Remote Host…".into(), true, false, true));
    rows
}

pub use wheel_plugin_view::symbols::{Symbols, tint};

/// An SF Symbol as an image AppKit drew, cached in `cache`; None for a name the system lacks.
/// Every window and the menu bar's popover draw their symbols through this.
pub fn symbol(cache: &Symbols, name: &str, size: f32, color: u32) -> Option<gpui::AnyElement> {
    wheel_plugin_view::symbols::symbol(cache, crate::appkit::images::symbol, name, size, color)
}

/// The image `symbol` draws, cached by name, size and colour, and its size.
pub fn symbol_image(cache: &Symbols, name: &str, size: f32, color: u32) -> Option<(Arc<Image>, f32, f32)> {
    wheel_plugin_view::symbols::symbol_image(cache, crate::appkit::images::symbol, name, size, color)
}

pub use wheel_views::tile::{TileArt, Tiles, tile_div};
/// Pixels per point a mark is drawn at: a Mac display draws at most 2.
const BACKING: f32 = 2.;

/// The Server stopped notice's words (ServerStoppedNotice).
pub const SERVER_STOPPED_TITLE: &str = "Wheel Server is stopped";
pub const SERVER_STOPPED_HINT: &str = "Start it from the Wheel item in the menu bar.";

impl Client {
    // MARK: The title row

    /// The row as laid out for the window's current size and state.
    pub fn title_row(&self) -> header::Row {
        let name = match self.space() {
            Some(space) => space.name.clone(),
            None if matches!(self.link, Link::Incompatible { .. }) => "Wheel".into(),
            None => "waiting for wheeld".into(),
        };
        let group = crate::directory::groups().into_iter().find(|g| g.key == self.server());
        // This Mac's own wheeld reads "This Mac", as Rex names the local host.
        let (host, host_icon) = match group.as_ref() {
            _ if self.server() == "local" => ("This Mac".to_owned(), "laptopcomputer".to_owned()),
            Some(g) => (g.name.clone(), g.icon().to_owned()),
            None => (self.server().to_owned(), "laptopcomputer".to_owned()),
        };
        // With no session listed (an older wheeld), the pill names the space as the row did before sessions.
        let session = self.sessions.iter().find(|s| Some(&s.id) == self.session_id.as_ref()).map_or(name, |s| s.name.clone());
        let tabs = self.session_spaces().iter().map(|s| header::Tab { id: s.id.clone(), name: s.name.clone(), marks: s.shown().filter(|l| l.kind != "empty").map(header::tile).collect(), shown: Some(&s.id) == self.space_id.as_ref() }).collect();
        let buttons = self.view_buttons();
        let pinned = self.pinned_modes();
        let pins = pinned.iter().filter_map(|m| buttons.iter().find(|b| b.mode == *m).cloned()).collect();
        let active = buttons.iter().find(|b| b.mode == self.win.mode).cloned();
        let more = header::Badge::any(buttons.iter().filter(|b| b.mode != self.win.mode && !pinned.contains(&b.mode)).map(|b| &b.badge));
        header::row(self.win.viewport.0, &header::Shown { session, host, host_icon, tabs, pins, active, more, sidebar: self.sidebar_shown(), waiting: wheel_gpui_core::agent_list::waiting(&crate::directory::agents()) })
    }
    /// Full screen has no macOS lights (its title bar stays hidden so it never covers the grid's top
    /// edge), so the window's lights are drawn in a pill where the windowed ones sit: red closes the
    /// window, green leaves full screen, and the middle one stays grey since a full-screen window
    /// cannot minimize. As on macOS, the pointer over any of them shows the glyphs of both live ones.
    pub(super) fn full_screen_lights(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if !self.win.fullscreen || self.is_little() {
            return None;
        }
        const GLYPH: u32 = 0x1f1f1f;
        let light = |id: &'static str, x: f32, color: u32, tip: &'static str, glyph: Option<&str>| {
            let mark = glyph.and_then(|name| self.symbol(name, 8., GLYPH)).map(|g| {
                div().absolute().inset_0().flex().items_center().justify_center().invisible().group_hover("fs-lights", |s| s.visible()).child(g)
            });
            div().id(id).absolute().left(px(x)).top(px(7.)).w(px(14.)).h(px(14.)).rounded_full().bg(rgb(color)).tooltip(crate::tooltip::tip(tip)).children(mark)
        };
        let close = light("fs-close", 8., 0xff5f57, "Close window", Some("xmark"))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.request_close_window();
                cx.stop_propagation();
                cx.notify();
            }));
        let minimize = light("fs-minimize", 28., 0x4d4d52, "Full screen cannot minimize", None);
        let zoom = light("fs-exit", 48., 0x28c840, "Exit full screen", Some("arrow.down.right.and.arrow.up.left"))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, window, cx| {
                window.toggle_fullscreen();
                cx.stop_propagation();
            }));
        let pill = div().id("fs-lights").group("fs-lights").absolute().left(px(header::LIGHTS_X - 8.)).top(px(header::LIGHTS_Y - 7.)).w(px(70.)).h(px(28.)).rounded_full().bg(rgb(racks::TITLEBAR_HOST_PILL))
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(close).child(minimize).child(zoom);
        Some(div().absolute().left_0().top_0().w(px(header::LIGHTS_W)).h(px(header::HEIGHT)).child(pill))
    }

    /// The row's chips: every button, tab and the title, with the rectangle a check presses.
    pub fn header_chips(&self) -> Vec<header::Chip> {
        self.title_row().chips
    }

    /// Ask wheeld for the `[[title.button]]` entries of every space (`fresh`: a `status` reply,
    /// so every space is asked again) or of the spaces not asked yet, and forget spaces gone.
    pub fn ask_title_buttons(&mut self, fresh: bool) {
        let ids: Vec<String> = self.spaces.iter().map(|s| s.id.clone()).collect();
        self.title_buttons.retain(|id, _| ids.contains(id));
        self.title_asked.retain(|id| ids.contains(id));
        if fresh {
            self.title_asked.clear();
        }
        for id in ids {
            if self.title_asked.insert(id.clone()) {
                // wheeld answers only a request with an id.
                let req = self.req();
                self.send(&ClientMsg::TitleButtonLs { req: Some(req), space: id, pane: self.focus.current.clone() });
            }
        }
    }
    /// The title row's replies: the entries for a space, and the session this window made.
    pub fn on_title_message(&mut self, message: &ServerMsg) -> bool {
        match message {
            ServerMsg::TitleButtons { space, buttons, .. } | ServerMsg::TitleButtonsChanged { space, buttons } => {
                if self.title_buttons.get(space) != Some(buttons) {
                    let listed: Vec<String> = buttons.iter().map(|b| if b.hidden { format!("{} hidden", b.id) } else { format!("{}:{}", b.id, if b.side == TitleSide::Left { "left" } else { "right" }) }).collect();
                    self.log(format!("title buttons for {space}: {}", if listed.is_empty() { "none".to_owned() } else { listed.join(", ") }));
                    self.title_buttons.insert(space.clone(), buttons.clone());
                }
                // wheeld sends a new space's list before the layout that lists it; that is its answer.
                self.title_asked.insert(space.clone());
                true
            }
            ServerMsg::Usage { board, .. } => {
                self.take_usage_board(board);
                true
            }
            ServerMsg::StripChanged { space, strip } => {
                match strip {
                    Some(text) => self.strips.insert(space.clone(), text.clone()),
                    None => self.strips.remove(space),
                };
                true
            }
            ServerMsg::Created { req, id, .. } if self.session_show_req == Some(*req) => {
                self.session_show_req = None;
                self.session_to_show = Some(id.clone());
                // The layout may already list it; else the next layout shows it.
                self.show_made_session();
                false
            }
            _ => false,
        }
    }
    /// A press on a chip of the row.
    pub fn press_title(&mut self, hit: &Hit) {
        self.press(format!("title {}", header::frame_id(hit).unwrap_or_else(|| "title".into())));
        // A press away from the tab being renamed drops the edit.
        if self.rename.as_ref().is_some_and(|r| r.pane.is_none() && *hit != Hit::Tab(r.space.clone())) {
            self.cancel_rename();
        }
        // A press on any other control dismisses an open menu, as a press outside a menu does.
        if !matches!(hit, Hit::SessionMenu | Hit::Mode | Hit::ModeArrow | Hit::Host | Hit::Agents) {
            self.close_title_menu();
        }
        match hit {
            Hit::Host => if self.switcher_open() { self.close_title_menu() } else { self.open_switcher() },
            Hit::Tab(space) => {
                self.metrics.borrow_mut().pressed(space);
                self.select_space(&space.clone());
            }
            Hit::View(mode) => {
                let mode = if self.win.mode == *mode { "spaces".to_owned() } else { mode.clone() };
                self.set_mode(&mode);
            }
            Hit::Sidebar => self.toggle_sidebar(),
            Hit::SessionMenu => self.toggle_title_menu(TitleMenu::Session),
            Hit::Mode | Hit::ModeArrow => self.toggle_title_menu(TitleMenu::Mode),
            Hit::Agents => self.toggle_title_menu(TitleMenu::Agents),
            Hit::Plugin(id) => self.press_plugin(&id.clone()),
            Hit::Title => {}
            Hit::Processes => self.toggle_processes(),
            Hit::Palette => self.open_command_palette(crate::command_palette::Mode::Root),
            Hit::Pin => self.set_pinned(!self.win.pinned),
            Hit::NewSpace => self.create_space_here(),
            Hit::Settings => self.open_settings(),
        }
    }
    /// A press on a `[[title.button]]` entry: wheeld runs its command in the space's directory.
    /// An indicator, or a button its state disabled, takes no press.
    pub fn press_plugin(&mut self, id: &str) {
        let Some(space) = self.space_id.clone() else { return };
        let Some(info) = self.title_buttons.get(&space).and_then(|l| l.iter().find(|b| b.id == id)).cloned() else {
            self.log(format!("title button {id}: not in space {space}"));
            return;
        };
        if !info.has_command {
            self.log(format!("title button {id}: an indicator with no command; press ignored"));
            return;
        }
        if !info.enabled {
            self.log(format!("title button {id}: disabled by its state; press refused"));
            return;
        }
        self.log(format!("title button {id} pressed in space {space}"));
        self.send(&ClientMsg::TitleButtonPress { req: None, space, pane: self.focus.current.clone(), id: id.to_owned() });
    }
    /// What the window's body draws: `spaces` (the grid), `agents`, or a view's `<plugin>/<view>`.
    pub fn set_mode(&mut self, mode: &str) {
        self.close_title_menu();
        if !self.mode_offered(mode) {
            self.log(format!("window mode {mode}: no such mode"));
            return;
        }
        if self.win.mode == mode {
            return;
        }
        self.win.mode = mode.to_owned();
        self.log(format!("window {}: mode {mode}", &self.window_id[..self.window_id.len().min(12)]));
        // A view left ends its script.
        self.prune_plugins();
    }
    /// The pin: the window floats over every other while it is on.
    pub fn set_pinned(&mut self, on: bool) {
        if self.win.pinned == on {
            return;
        }
        self.win.pinned = on;
        self.publish();
        crate::appkit::window::pin(self.native.ns_view(), on);
        self.log(format!("window {} {}", &self.window_id[..self.window_id.len().min(12)], if on { "pinned" } else { "unpinned" }));
    }

    // MARK: The session and mode menus

    pub fn toggle_title_menu(&mut self, menu: TitleMenu) {
        if self.title_menu == Some(menu) {
            self.close_title_menu();
        } else {
            self.title_menu = Some(menu);
            self.agents_motion.borrow_mut().reset();
            self.menu = None;
            self.close_space_menu();
            self.sync_overlay();
        }
    }
    pub fn close_title_menu(&mut self) {
        if self.title_menu.take().is_some() {
            self.agents_motion.borrow_mut().reset();
            self.agents_moving.set(false);
            self.agents_ambient.set(false);
            self.sync_overlay();
        }
    }
    /// The rows of `menu`: the sessions with the shown one checked, New Session, Rename Session…
    /// and Close Session… (SessionMenu.swift); or the modes with the current one checked.
    pub fn title_menu_rows(&self, menu: TitleMenu) -> Vec<MenuRow> {
        match menu {
            // The switcher's rows are `switcher_rows`.
            TitleMenu::Switcher => vec![],
            TitleMenu::Session => session_rows(&crate::directory::groups(), &Shown { server: self.server(), session: self.session_id.as_deref(), up: self.link == Link::Up, sessions: &self.sessions }),
            TitleMenu::Title => vec![
                MenuRow { note: None, note_phase: None, mark: None, id: "rename-space".into(), title: "Rename Space…".into(), enabled: self.space_id.is_some(), checked: false, divided: false, heading: None, icon: None, detail: None },
                MenuRow { note: None, note_phase: None, mark: None, id: "rename-window".into(), title: "Rename Window…".into(), enabled: true, checked: false, divided: false, heading: None, icon: None, detail: None },
            ],
            TitleMenu::Agents => agent_rows(&crate::directory::agents(), &crate::directory::groups()),
            // Spaces first, every view after, the pinned ones marked.
            TitleMenu::Mode => {
                let pinned = self.pinned_modes();
                self.modes_offered().into_iter().map(|(id, title, icon)| {
                    let detail = if id == "spaces" { Some("default".to_owned()) } else { pinned.contains(&id).then(|| "pinned".to_owned()) };
                    MenuRow { note: None, note_phase: None, mark: None, checked: self.win.mode == id, divided: false, id: format!("mode:{id}"), title, enabled: true, heading: None, icon: Some(icon), detail }
                }).collect()
            }
        }
    }
    /// Run a row of the open menu, which closes.
    pub fn run_title_menu(&mut self, id: &str) {
        let Some(menu) = self.title_menu else { return };
        if menu == TitleMenu::Switcher {
            self.run_switcher(id);
            return;
        }
        let Some(row) = self.title_menu_rows(menu).into_iter().find(|r| r.id == id) else {
            self.log(format!("title menu: no row {id}"));
            return;
        };
        self.close_title_menu();
        if !row.enabled {
            self.log(format!("title menu: {id} not available"));
            return;
        }
        self.log(format!("title menu: {id}"));
        if let Some(key) = id.strip_prefix("server:") {
            self.log(format!("title menu: server {key} heading is not pressable"));
        } else if let Some(rest) = id.strip_prefix("session:") {
            match rest.split_once(':') {
                Some((server, session)) if server != self.server() => crate::directory::ask(crate::directory::Ask::Switch { window: self.window_id.clone(), server: server.to_owned(), session: session.to_owned() }),
                Some((_, session)) => self.select_session(session),
                None => self.select_session(rest),
            }
        } else if let Some((server, pane)) = id.strip_prefix("agent:").and_then(|r| r.rsplit_once(':')) {
            if let Err(why) = crate::directory::show_pane_of(&self.window_id, server, pane) {
                self.log(format!("title menu: agent {pane} on {server}: {why}"));
            }
        } else if let Some(space) = id.strip_prefix("space:") {
            self.select_space(space);
        } else if id == "add-server" {
            self.begin_add_server();
        } else if let Some(server) = id.strip_prefix("new-session:").filter(|s| *s != self.server()) {
            crate::directory::ask(crate::directory::Ask::NewSession { window: self.window_id.clone(), server: server.to_owned() });
        } else if let Some(mode) = id.strip_prefix("mode:") {
            self.set_mode(mode);
        } else if id == "new-session" || id.strip_prefix("new-session:").is_some() {
            // The Swift app shows the new session in the focused window once it exists.
            let taken: Vec<&str> = self.sessions.iter().map(|s| s.name.as_str()).collect();
            let name = header::session_name(&taken);
            let req = self.req();
            self.layout_reqs.insert(req);
            self.session_show_req = Some(req);
            let dir = Some(self.new_session_dir());
            self.send(&ClientMsg::SessionNew { req: Some(req), name, dir });
        } else if id == "rename-session" && let Some(session) = self.session_id.clone() {
            self.begin_session_rename(&session);
        } else if id == "rename-window" {
            self.begin_window_rename();
        } else if id == "rename-space" && let Some(space) = self.space_id.clone() {
            self.begin_rename(&space);
        } else if id == "close-session"
            && let Some(session) = self.session_id.clone()
        {
            self.ask_close_session(&session);
        }
    }
    /// A session this window asked for is listed now: show it.
    pub fn show_made_session(&mut self) {
        if let Some(id) = self.session_to_show.clone()
            && self.sessions.iter().any(|s| s.id == id)
        {
            self.session_to_show = None;
            self.select_session(&id);
        }
    }

    // MARK: Drawing

    /// An SF Symbol as an image the pane host drew, cached by name, size and colour; None for a
    /// name the system lacks.
    pub(super) fn symbol(&self, name: &str, size: f32, color: u32) -> Option<gpui::AnyElement> {
        symbol(&self.symbols, name, size, color)
    }

    /// A pane's tile, `size` points square with `radius` corners: its program's mark on the
    /// program's colour (a terminal's or browser's own among them), or its kind's lettermark
    /// `letters` points tall on a raised surface. The title row's tabs, the pane header and the sidebar's tabs all draw it.
    pub(super) fn pane_tile(&self, tile: header::Tile, size: f32, radius: f32, letters: f32, cx: &App) -> gpui::Div {
        tile_div(&self.tile_art(tile, size, cx), size, radius, letters)
    }

    /// What a tile draws, made once and cloneable: the mark's image on the tile's colour, or its lettermark.
    pub(super) fn tile_art(&self, tile: header::Tile, size: f32, cx: &App) -> TileArt {
        wheel_views::tile::TileSource { symbols: &self.symbols, tiles: &self.tiles, raster: crate::appkit::images::symbol, backing: BACKING }.art(tile, size, cx)
    }

    /// A press on chrome that stands for the window's title bar: one press moves the window, a
    /// double press zooms it. AppKit moves the window from no press of its own (the content view
    /// claims the whole title bar, gpui_macos `src/window.rs` on the zed mirror's `wheel` branch), so the title strip and a little
    /// window's strip each call this, and nothing else moves it.
    pub(super) fn window_drag(&mut self, from: &str, e: &MouseDownEvent, window: &mut Window) {
        let zoom = e.click_count >= 2;
        self.press(format!("window {} from {from}", if zoom { "zoom" } else { "drag" }));
        // A hidden window never moves or zooms; the press above is what a check reads.
        if self.hidden {
            return;
        }
        if zoom { window.titlebar_double_click() } else { window.start_window_move() }
    }

    /// The window's whole top strip, the height AppKit would drag a window from, under everything
    /// else: a press that nothing above it took moves the window, except one on a pane's title handle,
    /// which moves the pane. Drawn across the window so no part of the strip (the margin above a
    /// pane's header, the gap between panes, an empty or stopped view) is dead.
    pub(super) fn title_strip(&self, cx: &mut Context<Self>) -> gpui::Div {
        div().absolute().left_0().top_0().w(px(self.win.viewport.0)).h(px(header::HEIGHT))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, _| {
                if !this.over_pane_handle(f32::from(e.position.x), f32::from(e.position.y)) {
                    this.window_drag("title strip", e, window);
                }
            }))
    }

    /// The row: its pills and buttons.
    pub(super) fn title_element(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        self.warm_sidebar_symbols();
        let row = self.title_row();
        // While the sidebar shows, the grid rises into the row's place, and only the sidebar's top row is title bar.
        let w = if self.sidebar_shown() { self.sidebar_rect().w } else { self.win.viewport.0 };
        let mut bar = div().absolute().left_0().top_0().w(px(w)).h(px(header::HEIGHT)).bg(rgb(racks::WINDOW_BG));
        // A hairline between two tabs neither of which is shown, as Rex separates its tabs.
        let mut prev_tab: Option<bool> = None;
        for chip in row.chips {
            if let Hit::Tab(_) = chip.hit {
                if prev_tab == Some(false) && !chip.active {
                    let x = chip.rect.x - header::TAB_GAP / 2. - 0.5;
                    bar = bar.child(div().absolute().left(px(x)).top(px(chip.rect.y + 8.)).w(px(1.)).h(px(chip.rect.h - 16.)).bg(rgb(racks::PANE_BORDER)));
                }
                prev_tab = Some(chip.active);
            }
            let (r, hit) = (chip.rect, chip.hit.clone());
            let mut el = div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h)).flex().items_center().justify_center().overflow_hidden().whitespace_nowrap();
            match &chip.hit {
                Hit::Host => {
                    // The host's mark, then the session's name over the host's (Rex's session picker), each cut at the end.
                    // Spaces mode draws no window title, so Rename Window's field takes the session's line.
                    let name = if self.renaming_window() {
                        div().min_w(px(0.)).overflow_hidden().child(self.window_title_element(&chip.label))
                    } else {
                        div().overflow_hidden().text_ellipsis().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_PRIMARY)).child(chip.label.clone())
                    };
                    el = el.justify_start().gap(px(8.)).px(px(8.)).rounded(px(8.)).cursor_pointer().hover(|s| s.bg(rgb(racks::TITLEBAR_HOST_PILL)))
                        .children(self.symbol(&chip.icon, 16., racks::TEXT_SECONDARY))
                        .child(div().flex().flex_col().min_w(px(0.)).overflow_hidden().line_height(px(13.))
                            .child(name)
                            .child(div().overflow_hidden().text_ellipsis().text_size(px(10.5)).text_color(rgb(racks::TEXT_SECONDARY)).child(chip.detail.clone())));
                }
                Hit::Tab(space) => {
                    let space = space.clone();
                    let renaming = self.rename.as_ref().filter(|rn| rn.space == space && rn.pane.is_none()).cloned();
                    // A space in a little window shows the way back where the × is.
                    let away = self.little_showing(&space).is_some();
                    let group = gpui::SharedString::from(format!("tab-{space}"));
                    let label: gpui::AnyElement = match &renaming {
                        Some(rn) => div().flex_1().min_w(px(0.)).h(px(20.)).px(px(4.)).rounded_sm().bg(rgb(racks::BG_PANE)).border_1().border_color(rgb(if rn.error.is_some() { racks::STOPPED } else { racks::ACCENT }))
                            .overflow_hidden().whitespace_nowrap().text_xs().flex().items_center().child(self.field_element(&super::fields::FieldId::SpaceName, &rn.draft)).into_any_element(),
                        None => div().flex_1().min_w(px(0.)).overflow_hidden().text_ellipsis().text_size(px(12.5)).text_color(rgb(if chip.active { racks::TEXT_PRIMARY } else { racks::TEXT_SECONDARY })).child(chip.label.clone()).into_any_element(),
                    };
                    let (close_id, menu_id, control_id) = (space.clone(), space.clone(), space.clone());
                    let close = div().w(px(header::TAB_CLOSE)).h(px(header::TAB_CLOSE)).flex_none().rounded(px(5.)).flex().items_center().justify_center().text_size(px(13.)).text_color(rgb(racks::TEXT_SECONDARY))
                        .hover(|s| s.bg(rgb(racks::TITLEBAR_BUTTON)))
                        .when(!chip.active && !away, |d| d.invisible().group_hover(group.clone(), |s| s.visible()))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if away {
                                this.press(format!("back space {close_id}"));
                                this.bring_back(&close_id, cx);
                            } else {
                                this.press(format!("close space {close_id}"));
                                this.ask_close_space(&close_id);
                            }
                            cx.notify();
                        }))
                        .child(if away { "↩" } else { "×" });
                    el = el.group(group.clone())
                        .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.close_title_menu();
                            this.open_space_menu(&format!("tab:{menu_id}"), f32::from(e.position.x), f32::from(e.position.y));
                            cx.notify();
                        }))
                        .capture_any_mouse_down(cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            // A control-click asks for the menu, as a right press does.
                            if e.button == MouseButton::Left && e.modifiers.control {
                                cx.stop_propagation();
                                this.open_space_menu(&format!("tab:{control_id}"), f32::from(e.position.x), f32::from(e.position.y));
                                cx.notify();
                            }
                        }));
                    // A tile per pane (three at most, overlapping, then +n), then the space's name; the shown tab is filled and outlined.
                    let tiles = chip.marks.iter().take(header::TILES_MAX).enumerate().map(|(i, tile)| {
                        self.pane_tile(*tile, header::TILE, 5., 7.5, cx).absolute().left(px(i as f32 * header::TILE_STEP)).top_0()
                            .border_1().border_color(rgb(racks::WINDOW_BG))
                    }).collect::<Vec<_>>();
                    let shown = chip.marks.len().min(header::TILES_MAX);
                    let stack_w = if shown == 0 { 0. } else { header::TILE + (shown as f32 - 1.) * header::TILE_STEP };
                    let more = chip.marks.len().saturating_sub(header::TILES_MAX);
                    el = el.justify_start().gap(px(8.)).px(px(8.)).rounded(px(8.)).cursor_pointer().border_1()
                        .border_color(rgb(if chip.active { racks::PANE_BORDER_FOCUSED } else { racks::WINDOW_BG }))
                        .bg(rgb(if chip.active { racks::TITLEBAR_SESSION_PILL } else { racks::WINDOW_BG }))
                        .when(!chip.active, |d| d.hover(|s| s.bg(rgb(racks::TITLEBAR_HOST_PILL))))
                        .when(shown > 0, |d| d.child(div().relative().flex_none().w(px(stack_w)).h(px(header::TILE)).children(tiles)))
                        .when(more > 0, |d| d.child(div().flex_none().text_size(px(10.)).text_color(rgb(racks::TEXT_TERTIARY)).child(format!("+{more}"))))
                        .child(label)
                        .child(close);
                }
                Hit::Sidebar | Hit::View(_) | Hit::Mode | Hit::Palette | Hit::Agents | Hit::NewSpace if r.w == header::GLYPH => {
                    // A bare 28 pt glyph button, filled only under the pointer; the shown view's is filled
                    // in the accent with its glyph on it. A badge is a count pill or a dot at its corner; the Agents button's is always a dot.
                    let colour = if chip.active { racks::ON_ACCENT } else if chip.enabled { racks::TEXT_SECONDARY } else { racks::TEXT_TERTIARY };
                    let face: gpui::AnyElement = match &chip.hit {
                        Hit::Palette => div().text_size(px(14.)).line_height(px(14.)).text_color(rgb(colour)).child("⌘").into_any_element(),
                        _ => self.symbol(&chip.icon, 14., colour).unwrap_or_else(|| div().child(chip.icon.clone()).into_any_element()),
                    };
                    let dot = tint(chip.tint.as_deref()).unwrap_or(racks::NEEDS_YOU);
                    el = el.rounded(px(6.)).cursor_pointer().child(face)
                        .when(chip.active, |d| d.bg(rgb(racks::ACCENT)))
                        .when(!chip.active, |d| d.hover(|s| s.bg(rgb(racks::TITLEBAR_BUTTON))));
                    el = match chip.badge.clone() {
                        // The Agents button only says that something waits, not how many.
                        Some(_) if chip.hit == Hit::Agents => el.child(div().absolute().top(px(3.)).right(px(3.)).w(px(7.)).h(px(7.)).rounded(px(3.5)).bg(rgb(dot))),
                        Some(count) => el.child(div().absolute().top(px(-3.)).right(px(-4.)).min_w(px(14.)).h(px(14.)).px(px(3.)).rounded(px(7.)).flex().items_center().justify_center()
                            .bg(rgb(dot)).text_color(rgb(racks::ON_ACCENT)).font_weight(FontWeight::BOLD).text_size(px(9.)).line_height(px(14.)).child(count)),
                        None => el.when(chip.dot, |d| d.child(div().absolute().top(px(2.)).right(px(2.)).w(px(8.)).h(px(8.)).rounded(px(4.)).bg(rgb(dot)))),
                    };
                }
                Hit::ModeArrow => {
                    // The arrow on the lit button's corner: a dark disc holding a small chevron.
                    el = el.rounded_full().cursor_pointer().bg(rgb(racks::TITLEBAR_BUTTON)).border_1().border_color(rgb(racks::WINDOW_BG))
                        .children(self.symbol("chevron.down", 7., racks::TEXT_PRIMARY));
                }
                Hit::Title => {
                    // A double click names the window; a right press opens the title's menu.
                    el = el.justify_start().child(self.window_title_element(&chip.label))
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                            this.press_title(&Hit::Title);
                            if e.click_count >= 2 && !this.renaming_window() {
                                this.begin_window_rename();
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }))
                        .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| {
                            this.toggle_title_menu(TitleMenu::Title);
                            cx.stop_propagation();
                            cx.notify();
                        }));
                }
                Hit::SessionMenu if chip.rect.w > header::BUTTON_W => {
                    // The server's mark in its colour, then the session's name cut at the end.
                    let mark = tint(chip.tint.as_deref()).unwrap_or(DIM);
                    el = el.justify_start().gap(px(5.)).px(px(6.)).rounded_md().cursor_pointer().hover(|s| s.bg(rgb(crate::racks::SURFACE_CARD))).text_xs().text_color(rgb(DIM))
                        .child(div().flex_none().w(px(16.)).flex().justify_center().children(self.symbol(&chip.icon, 13., mark)))
                        .child(div().min_w(px(0.)).overflow_hidden().text_ellipsis().whitespace_nowrap().child(chip.label.clone()));
                }
                _ => {
                    let plugin = matches!(chip.hit, Hit::Plugin(_));
                    let colour = if !chip.enabled { crate::racks::TEXT_TERTIARY } else if plugin { tint(chip.tint.as_deref()).unwrap_or(TEXT) } else { DIM };
                    // The queue's badge is a pill in its urgency's colour with dark text (design §8.1); other badges stay red.
                    let (badge_bg, badge_text) = (BADGE_RED, crate::racks::ON_ACCENT);
                    el = el.rounded_md().hover(|s| s.bg(rgb(crate::racks::SURFACE_CARD)));
                    if chip.pressable {
                        el = el.cursor_pointer();
                    }
                    let face: gpui::AnyElement = if chip.hit == Hit::Palette {
                        div().text_xs().font_weight(FontWeight::MEDIUM).text_color(rgb(colour)).child("⌘K").into_any_element()
                    } else {
                        self.symbol(&chip.icon, 13., colour).unwrap_or_else(|| div().text_xs().text_color(rgb(colour)).child(chip.icon.clone()).into_any_element())
                    };
                    el = el.child(div().relative().w(px(16.)).h(px(16.)).flex().items_center().justify_center().child(face).children(chip.badge.clone().map(|badge| {
                        div().absolute().top(px(-6.)).right(px(-8.)).px(px(3.)).rounded_full().bg(rgb(badge_bg)).text_color(rgb(badge_text)).font_weight(FontWeight::BOLD)
                            .text_size(px(8.)).line_height(px(11.)).child(badge)
                    })));
                }
            }
            if chip.pressable {
                el = el.on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    this.press_title(&hit);
                    cx.stop_propagation();
                    cx.notify();
                }));
            }
            bar = bar.child(el);
        }
        bar
    }

    /// What the title row puts over the window: the open menu, and under a tab why its new name was
    /// refused. The root adds them after the grid and the sidebar, so neither draws over them or
    /// takes their presses.
    pub(super) fn title_overlays(&self, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        self.title_menu_element(cx).into_iter().chain(self.tab_rename_error()).collect()
    }

    fn tab_rename_error(&self) -> Option<gpui::Div> {
        let rename = self.rename.as_ref().filter(|r| r.pane.is_none())?;
        let error = rename.error.clone()?;
        let tab = self.header_chips().into_iter().find(|c| c.hit == Hit::Tab(rename.space.clone()))?.rect;
        Some(div().absolute().left(px(tab.x)).top(px(tab.y + tab.h + 2.)).w(px(tab.w)).px(px(6.)).py(px(2.)).rounded_md().bg(rgb(racks::SURFACE_SHEET)).text_xs().text_color(rgb(racks::STOPPED)).child(error))
    }

    /// The open menu's card and its rows, each at its rectangle under the menu's button; what
    /// the element draws and a check presses.
    pub fn title_menu_placed(&self) -> Option<(Rect, Vec<(MenuRow, Rect)>)> {
        let menu = self.title_menu.filter(|m| *m != TitleMenu::Switcher)?;
        let chips = self.header_chips();
        // While the sidebar shows, the Agents button is the one in its top row.
        let sidebar_agents = self.sidebar_shown().then(|| wheel_gpui_core::sidebar::top(self.sidebar_rect()).agents);
        let anchor = match menu {
            TitleMenu::Agents if sidebar_agents.is_some() => sidebar_agents?,
            // The list opens under More or the arrow.
            TitleMenu::Mode => chips.iter().find(|c| c.hit == Hit::Mode).or_else(|| chips.iter().find(|c| c.hit == Hit::ModeArrow)).map(|c| c.rect)?,
            _ => chips.into_iter().find(|c| c.hit == match menu { TitleMenu::Session => Hit::SessionMenu, TitleMenu::Title => Hit::Title, TitleMenu::Agents => Hit::Agents, TitleMenu::Switcher | TitleMenu::Mode => Hit::Host })?.rect,
        };
        let agents = menu == TitleMenu::Agents;
        let width = if agents { AGENTS_W } else { MENU_W };
        // A menu under a button near the right edge opens leftward to stay inside the window.
        let left = anchor.x.min(self.win.viewport.0 - width - 8.).max(0.);
        let top = anchor.y + anchor.h + 2.;
        let mut y = top + 4.;
        let mut placed = vec![];
        for row in self.title_menu_rows(menu) {
            if row.divided {
                y += 7.;
            }
            if agents && row.heading.is_some() && !placed.is_empty() {
                y += AGENT_GROUP_GAP - AGENT_GAP;
            }
            let (h, gap) = match (agents, &row.heading, &row.icon, &row.note) {
                (true, Some(_), ..) => (AGENT_HEADING_H, AGENT_HEADING_GAP),
                (true, None, Some(_), note) => (AGENT_CARD_H + if note.is_some() { AGENT_NOTE_H } else { 0. }, AGENT_GAP),
                _ => (MENU_ROW_H, 0.),
            };
            placed.push((row, Rect { x: left + 4., y, w: width - 8., h }));
            y += h + gap;
        }
        // The agents' list can be longer than the window: its popover stops above the bottom row and scrolls.
        let h = y + 4. - top;
        let h = if agents { agents_height(h, self.win.viewport.1, top) } else { h };
        Some((Rect { x: left, y: top, w: width, h }, placed))
    }
    /// The open menu under its button.
    fn title_menu_element(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.switcher_open() {
            return self.switcher_element(cx);
        }
        let (card_rect, rows) = self.title_menu_placed()?;
        if self.title_menu == Some(TitleMenu::Agents) {
            return Some(self.agents_popover(card_rect, rows, cx));
        }
        let mut card = div().absolute().left(px(card_rect.x)).top(px(card_rect.y)).w(px(card_rect.w)).h(px(card_rect.h)).rounded_md().bg(rgb(CARD_BG)).border_1().border_color(rgb(LINE))
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()));
        for (row, r) in rows {
            if row.divided {
                card = card.child(div().absolute().left(px(8.)).top(px(r.y - card_rect.y - 4.)).w(px(card_rect.w - 16.)).h(px(1.)).bg(rgb(LINE)));
            }
            if let Some((icon, color)) = &row.heading {
                // A server's heading: its mark and name, dimmed while it is down; never pressed.
                let colour = tint(color.as_deref()).unwrap_or(DIM);
                card = card.child(div().absolute().left(px(r.x - card_rect.x)).top(px(r.y - card_rect.y)).w(px(r.w)).h(px(r.h)).px_2().flex().items_center().gap_2().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(rgb(DIM))
                    .child(div().w(px(14.)).flex_none().flex().justify_center().children(self.symbol(icon, 11., colour)))
                    .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(row.title.clone())));
                continue;
            }
            let id = row.id.clone();
            let mut el = div().absolute().left(px(r.x - card_rect.x)).top(px(r.y - card_rect.y)).w(px(r.w)).h(px(r.h)).px_2().rounded_sm().flex().items_center().gap_2().text_color(rgb(if row.enabled { TEXT } else { crate::racks::TEXT_TERTIARY }))
                .child(div().w(px(14.)).flex_none().text_xs().child(if row.checked { "✓" } else { "" }))
                .children(row.icon.as_ref().map(|icon| div().w(px(16.)).flex_none().flex().justify_center().children(self.symbol(icon, 13., if row.enabled { TEXT } else { crate::racks::TEXT_TERTIARY }))))
                .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(row.title.clone()))
                .children(row.detail.as_ref().map(|d| div().flex_none().text_xs().text_color(rgb(DIM)).child(d.clone())));
            if row.enabled {
                el = el.cursor_pointer().hover(|s| s.bg(rgb(SELECTED)));
            }
            card = card.child(el.on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                this.run_title_menu(&id);
                cx.stop_propagation();
                cx.notify();
            })));
        }
        Some(card)
    }

    /// The agents' popover: state headings over a card per agent, scrolling when it is long. Rows
    /// move as `agent_motion` says: the list eases in, a card changing group slides, a new one fades.
    fn agents_popover(&self, frame: Rect, rows: Vec<(MenuRow, Rect)>, cx: &mut Context<Self>) -> gpui::Div {
        use crate::racks;
        use wheel_chat::CardMark;
        use wheel_gpui_core::agent_motion::OPEN_RISE;
        let now = std::time::Instant::now();
        let total = crate::motion::duration();
        let targets: Vec<(String, f32)> = rows.iter().map(|(row, r)| (row.id.clone(), r.y - frame.y)).collect();
        let (placed, moving) = self.agents_motion.borrow_mut().frame(now, &targets, total);
        let open = self.agents_motion.borrow().open_progress(now, total);
        self.agents_moving.set(moving);
        self.agents_ambient.set(false);
        let content = rows.last().map_or(0., |(_, r)| r.y + r.h - frame.y) + 4.;
        let mut inner = div().relative().w_full().h(px(content));
        let here = self.server().to_owned();
        // A pill that says what the agent does right now shimmers, and any pill fades in when its words change; both ask for frames.
        let mut animating = false;
        let mut fades = self.note_fades.borrow_mut();
        fades.retain(|id, _| rows.iter().any(|(row, _)| &row.id == id));
        for ((row, r), at_y) in rows.into_iter().zip(placed) {
            let at = div().absolute().left(px(r.x - frame.x)).top(px(at_y.y)).w(px(r.w)).h(px(r.h)).opacity(at_y.alpha);
            let Some(harness) = row.icon.clone() else {
                inner = inner.child(at.px(px(8.)).flex().items_center().text_size(px(11.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_TERTIARY)).child(row.title.clone()));
                continue;
            };
            let current = row.id.strip_prefix("agent:").and_then(|r| r.rsplit_once(':'))
                .is_some_and(|(server, pane)| server == here && self.focus.current.as_deref() == Some(pane));
            let id = row.id.clone();
            let tile = self.pane_tile(header::kind_tile("agent", Some(&harness)), 22., 6., 9., cx);
            let text = |size: f32, colour: u32, words: String| div().w_full().whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(size)).line_height(px(size + 4.)).text_color(rgb(colour)).child(words);
            let asks = row.mark == Some(CardMark::Request);
            let mark: Option<gpui::AnyElement> = match row.mark {
                Some(CardMark::Request) => self.symbol("hand.raised.fill", 13., racks::NEEDS_YOU),
                Some(CardMark::WorkingDots) => Some(working_dots(racks::WORKING)),
                Some(CardMark::DoneDot) => Some(div().w(px(8.)).h(px(8.)).rounded_full().bg(rgb(crate::status::GREEN)).into_any_element()),
                Some(CardMark::None) | None => None,
            };
            inner = inner.child(at.px(px(8.)).child(div().size_full().px(px(10.)).rounded(px(12.)).flex().flex_col().justify_center().cursor_pointer().border_1()
                // The iPhone's card: a filled block, outlined in the needs-you colour while the agent waits.
                .bg(rgb(if current { racks::SURFACE_RAISED } else { racks::SURFACE_CARD }))
                .border_color(match (current, asks) {
                    (true, _) => rgb(racks::PANE_BORDER_FOCUSED),
                    (false, true) => rgba((racks::NEEDS_YOU << 8) | 0xb3),
                    (false, false) => rgb(racks::SURFACE_CARD),
                })
                .when(!current, |d| d.hover(|s| s.bg(rgb(racks::SURFACE_RAISED))))
                .child(div().w_full().flex().items_center().gap(px(8.))
                    .child(tile)
                    .child(div().flex_1().min_w(px(0.))
                        .child(text(13., TEXT, row.title.clone()).font_weight(FontWeight::SEMIBOLD))
                        .children(row.detail.clone().map(|d| text(11.5, DIM, d))))
                    .children(mark))
                // The pill is as wide as its message, up to the card's edge.
                .children(row.note.clone().map(|note| {
                    let (since, _) = fades.entry(row.id.clone()).and_modify(|(since, shown)| if *shown != note { *since = now; shown.clone_from(&note) }).or_insert((now - total, note.clone())).clone();
                    let fade = crate::motion::progress(now.saturating_duration_since(since).as_secs_f32(), total.as_secs_f32());
                    animating |= fade < 1. || row.note_phase.is_some();
                    let words: String = if note.chars().count() > 38 { note.chars().take(37).chain(std::iter::once('…')).collect() } else { note.clone() };
                    let pill = div().min_w(px(0.)).h(px(20.)).px(px(8.)).rounded_full().bg(rgb(racks::SURFACE_SELECTED)).opacity(fade)
                        .whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(11.5)).line_height(px(20.)).text_color(rgb(DIM));
                    let pill = match row.note_phase {
                        Some(phase) => pill.child(wheel_views::status::shimmer_words(&words, wheel_views::status::mix(racks::TEXT_SECONDARY, phase.tint(), 0.55), wheel_gpui_core::transcript::now_secs())),
                        None => pill.child(note),
                    };
                    div().w_full().pl(px(30.)).mt(px(4.)).flex().child(pill)
                }))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    this.run_title_menu(&id);
                    cx.stop_propagation();
                    cx.notify();
                }))));
        }
        drop(fades);
        self.agents_moving.set(moving);
        self.agents_ambient.set(animating);
        div().absolute().left(px(frame.x)).top(px(frame.y - (1. - open) * OPEN_RISE)).w(px(frame.w)).h(px(frame.h)).opacity(open).rounded(px(12.)).bg(rgb(CARD_BG)).border_1().border_color(rgb(LINE)).shadow_lg().overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(div().id("agents-popover").size_full().overflow_y_scroll().on_scroll_wheel(cx.listener(|_, _, _, cx| cx.stop_propagation())).child(inner))
    }

    /// Ask for the next frame while the agents list moves: a shown window's display link, a hidden
    /// one's 16 ms clock.
    pub(super) fn request_agents_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.agents_moving.get() {
            // A shimmer or a fade-in alone needs `AMBIENT_FRAME`, not every display refresh.
            if self.agents_ambient.get() {
                wheel_views::status::request_ambient_frame(window, cx);
            }
            return;
        }
        if !self.hidden {
            window.request_animation_frame();
        } else if self.agents_clock.is_none() {
            self.agents_clock = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
                let _ = this.update(cx, |client, cx| {
                    client.agents_clock = None;
                    cx.notify();
                });
            }));
        }
    }

    /// Whether the window shows the Server stopped notice in place of its grid: Stop Server ran
    /// from the menu and Start Server has not since (ContentView's `model.serverStoppedByMenu`).
    pub fn server_stopped_notice(&self) -> bool {
        super::server::with(|s| s.stopped_by_menu).unwrap_or(false)
    }

    /// How many panes the grid drew at the last render.
    pub fn grid_drawn_count(&self) -> usize {
        self.grid_drawn.len()
    }

    /// What every window says while the server is stopped from the menu (ServerStoppedNotice).
    pub(super) fn server_stopped_element(&self) -> gpui::Div {
        let r = self.grid_area();
        div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h)).flex().flex_col().items_center().justify_center().gap(px(8.))
            .rounded(px(10.)).border_1().border_color(rgb(crate::racks::LINE_DIVIDER)).bg(rgb(crate::racks::BG_PANE))
            .children(self.symbol("powersleep", 28., DIM))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)).child(SERVER_STOPPED_TITLE))
            .child(div().text_color(rgb(DIM)).child(SERVER_STOPPED_HINT))
    }

    // MARK: The bottom row

    /// The connection mark's symbol and its words, the tooltip (ConnectionMark).
    pub fn connection_badge(&self) -> (&'static str, &'static str) {
        let restart = self.server_restart();
        if restart.blocks() {
            return match restart.phase() {
                crate::restart::Phase::Failed => ("exclamationmark.triangle", "wheeld is not responding"),
                _ => ("arrow.triangle.2.circlepath", "Restarting wheeld…"),
            };
        }
        match self.link {
            Link::Up => ("checkmark", "Connected to wheeld"),
            Link::Connecting => ("arrow.triangle.2.circlepath", "Connecting to wheeld…"),
            Link::Down(_) | Link::Incompatible { .. } => ("exclamationmark.triangle", "Not connected to wheeld"),
        }
    }
    /// One mark for each server this window reaches, in the directory's order: `checkmark` while
    /// it answers, the spinner while it connects or restarts, `exclamationmark.triangle` when it
    /// does not answer. This window's own server reads from the link, which also knows a refusal.
    /// Its name is in the tooltip. Everything right of the marks is a plugin's.
    fn connection_marks(&self) -> Vec<(&'static str, bool, String)> {
        let here = self.server();
        let mut marks: Vec<(&'static str, bool, String)> = crate::directory::groups().into_iter().map(|g| {
            let name = if g.key == "local" { "This Mac".to_owned() } else { g.name.clone() };
            // Its own link says more than the directory's record, except during a first try.
            let first_try = matches!(self.link, Link::Connecting | Link::Down(_)) && !g.failed && g.behind.is_none();
            if g.key == here && !first_try && !g.restart.blocks() {
                let (icon, words) = self.connection_badge();
                return (icon, matches!(self.link, Link::Up), format!("{}: {}", name, words.replace("wheeld", "its server")));
            }
            // A restart that gave up on a server still down reads as not connected.
            let lost = g.restart.blocks() && g.restart.phase() == crate::restart::Phase::Failed;
            match (g.up, g.restart.blocks() && !lost, lost || g.failed || g.behind.is_some()) {
                (_, true, _) => ("arrow.triangle.2.circlepath", true, format!("{name}: restarting")),
                (true, false, _) if !lost => ("checkmark", true, format!("{name}: connected")),
                (_, false, false) => ("arrow.triangle.2.circlepath", true, format!("{name}: connecting")),
                (_, false, true) => ("exclamationmark.triangle", false, format!("{name}: not connected")),
            }
        }).collect();
        if marks.is_empty() {
            let (icon, words) = self.connection_badge();
            marks.push((icon, matches!(self.link, Link::Up), words.to_owned()));
        }
        marks
    }
    /// The row along the bottom edge: a mark for each server, then what the row's plugin pane
    /// draws, or the line a `[strip] command` printed.
    pub(super) fn bottom_row(&mut self, _window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let (w, h) = self.win.viewport;
        let marks = self.connection_marks();
        let hosted = self.sync_row_host();
        let mut row = div().absolute().left(px(header::MARGIN)).top(px(h - BOTTOM + 4.)).w(px((w - 2. * header::MARGIN).max(0.))).h(px(ROW_H)).flex().items_center().overflow_hidden().whitespace_nowrap().text_size(px(ROW_TEXT)).text_color(rgb(TEXT));
        let (shown, more) = stack_split(marks.iter().map(|(_, up, _)| *up).collect::<Vec<_>>().as_slice());
        let words = marks.iter().map(|(_, _, words)| words.as_str()).collect::<Vec<_>>().join("\n");
        let (step, stack_w) = stack_layout(shown.len(), more);
        let marks_w = stack_w + 8.;
        let mut stack = div().id("connections").relative().w(px(stack_w)).h(px(GLYPH_CELL)).flex_none().rounded(px(4.)).cursor_pointer()
            .hover(|s| s.bg(rgb(racks::SURFACE_RAISED))).tooltip(crate::tooltip::tip(&words))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.open_settings();
                this.settings_tab(crate::settings::Tab::Connections);
                this.sync_settings_window(cx);
                cx.stop_propagation();
                cx.notify();
            }));
        // The first mark is the most urgent one, so it is drawn last, on top.
        for (pos, slot) in shown.iter().enumerate().rev() {
            let (icon, up, _) = &marks[*slot];
            stack = stack.child(div().absolute().left(px(STACK_PAD + pos as f32 * step)).top(px(2.)).size(px(MARK_D)).rounded_full().bg(rgb(racks::BG_PANE)).border_1().border_color(rgb(racks::LINE_DIVIDER)).flex().items_center().justify_center()
                .children(self.symbol(icon, 10., if *up { DIM } else { ORANGE })));
        }
        if more > 0 {
            stack = stack.child(div().absolute().right(px(STACK_PAD)).top(px(0.)).h(px(GLYPH_CELL)).flex().items_center().text_color(rgb(DIM)).child(format!("+{more}")));
        }
        row = row.child(stack);
        row = row.child(div().w(px(8.)).flex_none());
        if let Some(runs) = self.strip_line() {
            return row.child(div().flex_1().min_w_0().overflow_hidden().text_color(rgb(DIM)).child(styled_line(&runs)));
        }
        let rest = (w - 2. * header::MARGIN - marks_w).max(0.);
        match hosted {
            Some(address) => row.child(self.page_view(&address, (rest, ROW_H), cx)),
            None => row,
        }
    }

    // MARK: The Usage window

    pub fn open_usage(&mut self) {
        if !self.usage_open {
            self.usage_open = true;
            self.log("usage window opened".into());
            self.sync_overlay();
        }
    }
    pub fn close_usage(&mut self) {
        if self.usage_open {
            self.usage_open = false;
            self.log("usage window closed".into());
            self.sync_overlay();
        }
    }
    pub fn toggle_usage(&mut self) {
        if self.usage_open { self.close_usage() } else { self.open_usage() }
    }
    /// Read every account's usage now (`usage` with `due_only` off), as Refresh All does.
    pub fn refresh_usage(&mut self, due_only: bool) {
        if self.link != Link::Up {
            return;
        }
        // A timer's read never clears a Refresh All still on its way.
        if !due_only {
            self.usage_refreshing = true;
        }
        // wheeld reads and answers only a request with an id.
        let req = self.req();
        self.send(&ClientMsg::Usage { req: Some(req), due_only });
    }
    /// A board arrived (a `usage` reply or a `usage_changed` push): the strip, the window and
    /// Settings › Usage draw it; a Refresh All is over.
    pub fn take_usage_board(&mut self, board: &wheel_proto::UsageBoard) {
        self.settings.usage = board.clone();
        self.usage_refreshing = false;
        self.log(format!("usage board agents={} meters={} labels={}",
            board.agents.iter().map(|a| format!("{}{}", a.id, if a.shown { "" } else { "(hidden)" })).collect::<Vec<_>>().join(","),
            board.meters.iter().map(|m| format!("{}:{}:{}", m.agent, m.window, strip::level_name(m.level))).collect::<Vec<_>>().join(","), board.labels.join(",")));
    }
    /// Give `window` of every `agent` login the strip level `level` (None: off): write
    /// `usage.meters` machine-wide.
    pub fn set_meter(&mut self, agent: &str, window: &str, level: Option<UsageMeterLevel>) {
        let value = strip::meters_setting(&self.settings.usage, agent, window, level);
        self.log(format!("usage meter {agent}:{window} {} -> usage.meters = {value}", level.map(strip::level_name).unwrap_or("off")));
        self.write_machine("usage.meters", value);
    }
    /// Turn a strip label on or off (`usage.labels`).
    pub fn toggle_usage_label(&mut self, label: &str) {
        let value = crate::settings::labels_setting(&self.settings.usage, label);
        self.log(format!("usage label {label} -> usage.labels = {value}"));
        self.write_machine("usage.labels", value);
    }
    /// List or unlist an agent (`usage.agents`).
    pub fn toggle_usage_agent(&mut self, agent: &str) {
        let value = crate::settings::agents_setting(&self.settings.usage, agent);
        self.log(format!("usage agent {agent} -> usage.agents = {value}"));
        self.write_machine("usage.agents", value);
    }
    /// The Usage window over the grid: a card per account of each coding agent shown, with
    /// Refresh All, Settings and Close in its title (UsageWindow).
    pub(super) fn usage_overlay(&mut self, width: f32, height: f32, cx: &mut Context<Self>) -> gpui::Div {
        let board = self.settings.usage.clone();
        let loaded = !board.agents.is_empty();
        let now = now_unix();
        let title = div().w_full().flex().items_center().justify_between().px_3().py_2().border_b_1().border_color(rgb(LINE))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Usage"))
            .child(div().flex().gap_2()
                .child(button("Refresh All", click(cx, |this| this.refresh_usage(false))))
                .child(button("Settings", click(cx, |this| {
                    this.close_usage();
                    this.open_settings();
                    this.settings_tab(crate::settings::Tab::Usage);
                })))
                .child(button("Close", click(cx, |this| this.close_usage()))));
        let mut body = div().id("usage-cards").flex_1().min_h(px(0.)).overflow_y_scroll().p(px(16.)).flex().flex_col().gap_3();
        let shown = strip::shown(&board);
        if shown.is_empty() {
            body = body.child(div().text_color(rgb(DIM)).child(if loaded { "No coding agent is set to show usage. Turn one on in Settings." } else { "Asking wheeld for usage…" }));
        }
        for agent in shown {
            if let Some(note) = strip::agent_note(agent) {
                body = body.child(div().flex().items_center().gap_2().text_color(rgb(DIM)).children(self.symbol("exclamationmark.triangle", 12., DIM)).child(format!("{}: {note}", agent.name)));
            }
            for account in &agent.accounts {
                body = body.child(self.usage_card(&board, agent, account, now, cx));
            }
        }
        let card = div().w(px(USAGE_W.min(width - 40.))).h(px(USAGE_H.min(height - 40.))).rounded_lg().bg(rgb(PANEL)).border_1().border_color(rgb(LINE)).flex().flex_col().overflow_hidden().text_color(rgb(TEXT))
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(title).child(body);
        div().absolute().left_0().top_0().w(px(width)).h(px(height)).bg(rgba(crate::racks::SCRIM_RGBA)).flex().items_center().justify_center()
            .on_mouse_down(MouseButton::Left, click(cx, |this| this.close_usage()))
            .child(card)
    }
    /// One account's card: its name, agent, billing chip and refresh; its note or its windows,
    /// each with a bar, the percentage, the reset and the Off / On picker that sets the
    /// strip's meter for this window of every login of the agent (UsageCard).
    fn usage_card(&self, board: &wheel_proto::UsageBoard, agent: &UsageAgent, account: &UsageAccount, now: i64, cx: &mut Context<Self>) -> gpui::Div {
        let mut head = div().flex().items_center().gap_2()
            .children(self.symbol("cpu", 14., DIM))
            .child(div().flex().flex_col().child(div().font_weight(FontWeight::SEMIBOLD).child(account.name.clone())).child(div().text_xs().text_color(rgb(DIM)).child(agent.name.clone())));
        if let Some(billing) = account.usage.reading.as_ref().and_then(|r| r.billing.clone()) {
            head = head.child(div().text_xs().px(px(6.)).py(px(1.)).rounded_full().bg(rgb(LINE)).child(billing));
        }
        head = head.child(div().flex_1()).child(if self.usage_refreshing {
            div().text_xs().text_color(rgb(DIM)).child("reading…")
        } else {
            div().cursor_pointer().children(self.symbol("arrow.clockwise", 12., DIM)).on_mouse_down(MouseButton::Left, click(cx, |this| this.refresh_usage(false)))
        });
        let mut card = div().w_full().p_3().rounded_lg().bg(rgb(BOX)).border_1().border_color(rgb(LINE)).flex().flex_col().gap(px(10.)).child(head);
        if let Some(note) = strip::account_note(account) {
            return card.child(div().flex().items_center().gap_2().text_color(rgb(ORANGE)).children(self.symbol("exclamationmark.triangle", 12., ORANGE)).child(note));
        }
        let stale = strip::is_stale(account);
        if stale {
            card = card.child(div().text_xs().text_color(rgb(ORANGE)).child(format!("Stale, read {} ago: {}", strip::age(account.usage.age_secs.unwrap_or(0)), account.usage.why.clone().unwrap_or_default())));
        }
        let reading = account.usage.reading.as_ref();
        let windows = reading.map(|r| r.windows.clone()).unwrap_or_default();
        for win in &windows {
            let current = strip::level(board, &agent.id, &win.id);
            let pace = strip::pace(win.resets_at.as_deref(), win.length_secs, now);
            let mut picker = div().flex().w(px(96.)).flex_none().rounded_sm().border_1().border_color(rgb(LINE)).overflow_hidden().text_xs();
            for (name, level) in [("Off", None), ("On", Some(UsageMeterLevel::Meter))] {
                let on = current.is_some() == level.is_some();
                let (a, w) = (agent.id.clone(), win.id.clone());
                picker = picker.child(div().flex_1().py(px(2.)).text_center().cursor_pointer().bg(rgb(if on { SELECTED } else { PANEL })).text_color(rgb(if on { TEXT } else { DIM })).child(name)
                    .on_mouse_down(MouseButton::Left, click(cx, move |this| this.set_meter(&a, &w, level))));
            }
            card = card.child(div().flex().items_center().gap_2()
                .child(div().w(px(96.)).flex_none().overflow_hidden().whitespace_nowrap().child(win.label.clone()))
                .child(div().flex_1().min_w(px(0.)).child(usage_bar_flex(win.pct, stale, pace)))
                .child(div().w(px(40.)).flex_none().text_right().child(strip::percent(win.pct)))
                .child(div().w(px(70.)).flex_none().text_xs().text_color(rgb(DIM)).child(strip::resets(win.resets_at.as_deref(), now).unwrap_or_default()))
                .child(picker));
        }
        if windows.is_empty() {
            card = card.child(div().text_color(rgb(DIM)).child(format!("No rate-limit window: {}.", reading.and_then(|r| r.billing.clone()).unwrap_or_else(|| "no plan limits".into()))));
        }
        card = card.child(div().h(px(1.)).bg(rgb(LINE)));
        if let Some(r) = reading {
            card = card.child(div().flex().justify_between().child(div().text_color(rgb(DIM)).child("Extra usage")).child(div().child(match r.extra_usage { Some(true) => "On", Some(false) => "Off", None => "Unknown" })));
            if let Some(email) = &r.email {
                card = card.child(div().flex().justify_between().child(div().text_color(rgb(DIM)).child("Account")).child(div().child(email.clone())));
            }
        }
        card
    }

    // MARK: State for checks

    /// The usage strip and window as `/state` `usage` carries them in the Swift app.
    pub fn usage_json(&self) -> Value {
        let board = &self.settings.usage;
        let now = now_unix();
        let strip_rows: Vec<Value> = strip::shown(board).into_iter().flat_map(|agent| match strip::agent_note(agent) {
            Some(note) => vec![json!({"agent": agent.id, "account": Value::Null, "note": note, "stale": false, "age_secs": Value::Null, "labels": [], "rows": []})],
            None => agent.accounts.iter().map(|account| json!({
                "agent": agent.id, "account": account.name, "note": strip::account_note(account), "stale": strip::is_stale(account), "age_secs": account.usage.age_secs,
                "labels": strip::labels(board, agent, account).into_iter().map(|(_, t)| t).collect::<Vec<_>>(),
                "rows": strip::rows(board, agent, account).into_iter().map(|(w, level)| {
                    let pace = strip::pace(w.resets_at.as_deref(), w.length_secs, now);
                    json!({"id": w.id, "label": w.label, "pct": w.pct, "level": strip::level_name(level),
                        "pace": pace, "pace_points": strip::pace_points(w.pct, pace),
                        "resets": strip::countdown(w.resets_at.as_deref(), now)})
                }).collect::<Vec<_>>(),
            })).collect(),
        }).collect();
        let items = strip::items(board);
        json!({
            "window_open": self.usage_open,
            "loaded": !board.agents.is_empty(),
            "refreshing": self.usage_refreshing,
            "meters": board.meters.iter().map(|m| format!("{}:{}:{}", m.agent, m.window, strip::level_name(m.level))).collect::<Vec<_>>(),
            "labels": board.labels,
            "entries": items.iter().map(Item::id).collect::<Vec<_>>(),
            "strip": strip_rows,
            "agents": board.agents.iter().map(|agent| json!({
                "id": agent.id, "name": agent.name, "shown": agent.shown, "readable": agent.readable, "why": agent.why,
                "accounts": agent.accounts.iter().map(|account| json!({
                    "id": account.id, "name": account.name, "kind": format!("{:?}", account.usage.kind).to_lowercase(), "why": account.usage.why,
                    "billing": account.usage.reading.as_ref().and_then(|r| r.billing.clone()), "email": account.usage.reading.as_ref().and_then(|r| r.email.clone()),
                    "source": account.usage.source,
                    "rows": account.usage.reading.as_ref().map(|r| r.windows.iter().map(|w| json!({"id": w.id, "label": w.label, "pct": w.pct, "length_secs": w.length_secs,
                        "resets": strip::resets(w.resets_at.as_deref(), now), "level": strip::level(board, &agent.id, &w.id).map(strip::level_name).unwrap_or("off")})).collect::<Vec<_>>()).unwrap_or_default(),
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        })
    }
    /// The title row as `/state` `title` carries it: the entries per space, the open menu and its
    /// rows, the mode and the pin.
    pub fn title_json(&self) -> Value {
        let row = self.title_row();
        let mut state = json!({
            "buttons": self.title_buttons.iter().map(|(space, list)| (space.clone(), json!(list))).collect::<serde_json::Map<_, _>>(),
            "strips": self.strips.iter().map(|(space, text)| (space.clone(), json!(text))).collect::<serde_json::Map<_, _>>(),
            "strip_line": self.strip_line().map(|runs| runs.iter().map(|r| r.text.as_str()).collect::<String>()),
            "row": row.chips.iter().map(|c| json!({"id": header::frame_id(&c.hit).unwrap_or_else(|| "title".into()), "label": c.label, "icon": c.icon, "marks": c.marks.iter().map(|t| t.name()).collect::<Vec<_>>(), "badge": c.badge, "tint": c.tint, "enabled": c.enabled, "pressable": c.pressable, "active": c.active, "dot": c.dot, "frame": [c.rect.x, c.rect.y, c.rect.w, c.rect.h]})).collect::<Vec<_>>(),
            "menu": if self.switcher_open() { self.switcher_json() } else { json!(self.title_menu.map(|m| json!({"kind": match m { TitleMenu::Session => "session", TitleMenu::Mode => "mode", TitleMenu::Title => "title", TitleMenu::Agents => "agents", TitleMenu::Switcher => "switcher" },
                "moving": self.agents_moving.get(), "rows": self.title_menu_placed().map(|(_, rows)| rows.iter().map(|(r, rect)| json!({"note": r.note, "note_phase": r.note_phase.map(|p| format!("{p:?}")), "id": r.id, "title": r.title, "icon": r.icon, "detail": r.detail, "enabled": r.enabled, "checked": r.checked, "heading": r.heading.is_some(), "card_mark": r.mark.map(|m| format!("{m:?}")), "mark": r.heading.as_ref().map(|(icon, color)| json!({"icon": icon, "color": color})), "frame": [rect.x, rect.y, rect.w, rect.h]})).collect::<Vec<_>>()).unwrap_or_default()}))) },
            "mode": self.win.mode,
            "pinned": self.win.pinned,
            "place": crate::windows::with(|r| r.places.get(&self.window_id).cloned()),
            "connection_badge": self.connection_badge().1,
        });
        // The strip AppKit would drag the window from and whether it leaves it to the app (null: AppKit would not say).
        state["bar"] = crate::appkit::window::title_bar_left_to_app(self.native.ns_view()).map_or(Value::Null, |(left, strip)| json!({"left_to_app": left, "strip": strip}));
        state
    }
    /// The frames `GET /geometry` `title_buttons` lists, by the Swift ids.
    pub fn title_button_frames(&self) -> serde_json::Map<String, Value> {
        let frame = |r: Rect| json!([r.x, r.y, r.w, r.h]);
        self.header_chips().iter().flat_map(|c| {
            let close = match &c.hit {
                Hit::Tab(id) => Some((format!("tab-close-{id}"), frame(header::tab_close(c.rect)))),
                _ => None,
            };
            header::frame_id(&c.hit).map(|id| (id, frame(c.rect))).into_iter().chain(close)
        }).collect()
    }
}

/// The width of `text` at `size` in the window's font.
/// The agents' popover height: its content, held to the room above the bottom row, to 60% of the window and to 640.
fn agents_height(content: f32, window_h: f32, top: f32) -> f32 {
    let room = (window_h - BOTTOM - top - 8.).max(AGENT_CARD_H);
    content.min(room).min(AGENTS_MAX_H).min((window_h * AGENTS_MAX_FRACTION).max(AGENT_CARD_H))
}

#[cfg(test)]
mod agents_height_tests {
    use super::*;

    #[test]
    fn a_tall_window_does_not_stretch_the_list_and_a_short_one_holds_it_to_60_percent() {
        assert_eq!(agents_height(3000., 2000., 40.), 640.);
        assert!((agents_height(3000., 800., 40.) - 480.).abs() < 0.01);
        assert_eq!(agents_height(200., 800., 40.), 200.);
    }
}

pub(super) fn text_width(window: &Window, text: &str, size: f32) -> f32 {
    let style = window.text_style();
    let run = TextRun { len: text.len(), font: style.font(), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
    f32::from(window.text_system().layout_line(text, px(size), &[run], None).width)
}

/// Seconds since the Unix epoch now.
pub(super) fn now_unix() -> i64 {
    (super::settings::now_ms() / 1000) as i64
}


/// The same bar taking the width it is given (the Usage window's rows).
fn usage_bar_flex(pct: f64, stale: bool, pace: Option<f64>) -> gpui::Div {
    let mut bar = div().relative().w_full().h(px(strip::BAR_H)).rounded_full().bg(rgb(strip::TRACK)).overflow_hidden()
        .child(div().h(px(strip::BAR_H)).w(relative(pct.clamp(0., 100.) as f32 / 100.)).min_w(px(strip::BAR_H)).rounded_full().bg(rgb(strip::bar_fill(pct, stale))));
    if let Some(pace) = pace {
        bar = bar.child(div().absolute().top_0().left(relative(pace.clamp(0., 1.) as f32)).w(px(1.5)).h(px(strip::BAR_H)).bg(rgb(crate::racks::TEXT_PRIMARY)));
    }
    bar
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(key: &str, up: bool, sessions: &[&str]) -> crate::directory::Group {
        crate::directory::Group { key: key.into(), id: String::new(), name: key.to_uppercase(), icon: String::new(), color: Some("blue".into()), platform: "linux_amd64".into(), up, restart: Default::default(), asked: None, update: None, failed: false, behind: None, source: String::new(), sessions: sessions.iter().map(|s| (s.to_string(), format!("{s} name"))).collect(), tabs: vec![] }
    }

    #[test]
    fn one_server_lists_todays_rows_then_add_server() {
        let sessions = vec![Session { id: "s1".into(), name: "One".into(), spaces: vec![] }, Session { id: "s2".into(), name: "Two".into(), spaces: vec![] }];
        let rows = session_rows(&[group("local", true, &["s1", "s2"])], &Shown { server: "local", session: Some("s2"), up: true, sessions: &sessions });
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["session:s1", "session:s2", "new-session", "rename-session", "close-session", "add-server"]);
        assert!(rows[1].checked && !rows[0].checked);
        assert!(rows.iter().all(|r| r.heading.is_none()), "no heading and no mark with one server");
    }

    #[test]
    fn two_servers_group_by_server_and_disable_a_down_ones_rows() {
        let sessions = vec![Session { id: "s1".into(), name: "Fresh".into(), spaces: vec![] }];
        let groups = [group("local", true, &["stale"]), group("b", false, &["t1"])];
        let rows = session_rows(&groups, &Shown { server: "local", session: Some("s1"), up: true, sessions: &sessions });
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["server:local", "session:local:s1", "server:b", "session:b:t1", "new-session:local", "new-session:b", "rename-session", "close-session", "add-server"]);
        let row = |id: &str| rows.iter().find(|r| r.id == id).unwrap();
        assert_eq!(row("session:local:s1").title, "Fresh", "the window's own server lists the sessions it holds");
        assert!(row("session:local:s1").checked && row("session:local:s1").enabled);
        assert!(!row("session:b:t1").enabled && !row("new-session:b").enabled, "a down server's rows are disabled");
        assert!(row("server:local").heading.as_ref().is_some_and(|h| h.0 == "server.rack" && h.1.as_deref() == Some("blue")));
        assert!(row("server:b").heading.as_ref().is_some_and(|h| h.1.is_none()), "a down server's mark is dimmed");
        assert!(!row("server:b").enabled);
        assert_eq!(row("new-session:b").title, "New Session on B");
    }

    #[test]
    fn tint_spells_grey_two_ways_and_ignores_unknown_names() {
        assert_eq!(tint(Some("grey")), tint(Some("gray")));
        assert_eq!(tint(Some("teal")), Some(0x40c8e0));
        assert_eq!(tint(Some("chartreuse")), None);
        assert_eq!(tint(None), None);
    }

}

/// The step between marks and the stack's width for `shown` marks and `more` left out: a cell apart
/// while they fit [`STACK_BUDGET`], closer together (overlapping) once they do not.
pub(super) fn stack_layout(shown: usize, more: usize) -> (f32, f32) {
    let more_w = if more > 0 { MORE_W } else { 0. };
    let gaps = shown.saturating_sub(1) as f32;
    let step = if gaps == 0. { 0. } else { GLYPH_CELL.min((STACK_BUDGET - 2. * STACK_PAD - MARK_D - more_w) / gaps) };
    (step, 2. * STACK_PAD + gaps * step + MARK_D + more_w)
}

/// Which marks the stack draws and how many it leaves out: the servers with a problem first, then
/// the rest in the directory's order, at most [`STACK_MARKS`]. Each entry of `up` is one server.
pub(super) fn stack_split(up: &[bool]) -> (Vec<usize>, usize) {
    let mut order: Vec<usize> = (0..up.len()).collect();
    order.sort_by_key(|i| up[*i]);
    order.truncate(STACK_MARKS);
    (order, up.len().saturating_sub(STACK_MARKS))
}

#[cfg(test)]
mod stack_tests {
    use super::{stack_layout, stack_split};

    #[test]
    fn a_problem_is_drawn_first_and_the_rest_count_as_more() {
        assert_eq!(stack_split(&[true, true]), (vec![0, 1], 0));
        assert_eq!(stack_split(&[true, true, true, false, true, true, true]), (vec![3, 0, 1, 2, 4], 2));
    }

    #[test]
    fn marks_sit_a_cell_apart_and_overlap_only_when_crowded() {
        assert_eq!(stack_layout(3, 0), (24., 74.));
        assert_eq!(stack_layout(5, 0), (18.5, 100.));
        assert_eq!(stack_layout(5, 2), (13., 100.));
    }
}

/// Three dots, each rising and fading in turn, the iPhone's `WorkingDots`.
fn working_dots(colour: u32) -> gpui::AnyElement {
    use gpui::{Animation, AnimationExt};
    let mut row = div().w(px(21.)).h(px(8.)).flex().items_center().gap(px(3.)).flex_none();
    for i in 0..3 {
        row = row.child(div().w(px(5.)).h(px(5.)).rounded_full().bg(rgb(colour)).with_animation(
            ("working-dot", i as usize),
            Animation::new(std::time::Duration::from_millis(1570)).repeat(),
            move |dot, t| {
                let phase = ((t * std::f32::consts::TAU - i as f32 * 0.9).sin() + 1.) / 2.;
                dot.opacity(0.35 + 0.65 * phase)
            },
        ));
    }
    row.into_any_element()
}
