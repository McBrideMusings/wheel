//! A pane's header (SpacesView.swift's PaneHeader): its buttons, its menu, and the drag that
//! swaps it with another pane or docks it beside one (PaneDrop.swift, AppModel.dragPane and
//! endPaneDrag); and wheeld's `space_focused`, which shows a space and focuses a pane
//! (AppModel.showRequested).
use super::*;
use super::commands::capitalized;
use serde_json::Value;
use crate::grid_drop::{self, GridDrop, Zone};
use crate::pane_header::{self, Control, Placement};
use wheel_proto::{MoveTarget, PaneSite, PaneView};

/// One entry of a pane header's menu (AppModel.HeaderMenuItem).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderMenuItem {
    pub id: String,
    pub title: String,
    pub enabled: bool,
}

/// The width and row height the header menu draws with.
pub const MENU_W: f32 = 300.0;
pub const MENU_ROW_H: f32 = 22.0;
/// The browser ⋯ popover's width and the height of its icon strip.
const MORE_W: f32 = 214.0;
const MORE_STRIP_H: f32 = 52.0;
const MORE_ROW_H: f32 = 28.0;

/// The glyph a ⋯ popover's icon strip draws for a navigation item, none for a row.
fn more_strip_glyph(id: &str) -> Option<&'static str> {
    match id {
        "browser:forward" => Some("›"),
        "browser:reload" => Some("↻"),
        "browser:home" => Some("⌂"),
        _ => None,
    }
}
/// The side of one header button, the gap between two, and the glyph's size (D-Main: 22 pt
/// buttons with 13 pt glyphs in `pane.chromeIcon`).
const BUTTON: f32 = 22.0;
const BUTTON_GAP: f32 = 0.0;
const GLYPH: f32 = 13.0;
/// The title line's padding at each end (D-Main: 10 pt before the tile, 6 pt after the last
/// button), and the status dot with its gap after the buttons.
pub const HEADER_LEAD: f32 = 10.0;
/// The handle's padding around the tile and title; the header's lead gives it up, so the tile stays put.
pub const HANDLE_PAD: f32 = 4.0;
const HEADER_PAD: f32 = 6.0;
const DOT: f32 = 14.0;
/// The title's ideal width: a header that would squeeze it below this drops controls instead.
const TITLE_MIN: f32 = 64.0;

/// The menu the browser row's ⋯ opens: only the controls a narrow row drops.
pub const BROWSER_MORE: u8 = u8::MAX - 1;

/// The agents whose conversation a pane shows either in a terminal or as a chat.
const SWITCHABLE_AGENTS: [&str; 2] = ["claude", "codex"];

/// The menu item and button title for switching to `view`.
fn switch_title(view: PaneView) -> &'static str {
    if view == PaneView::Agent { "Show as Chat" } else { "Show in Terminal" }
}

/// The agent-view item's title: what choosing it switches the pane to.
pub(crate) fn agent_view_title(luau: bool) -> &'static str {
    if luau { "Show Native View" } else { "Show Luau View" }
}

/// The push item's title: what choosing it does to a pane that is `quiet` now.
fn push_title(quiet: bool) -> &'static str {
    if quiet { "Turn Notifications On" } else { "Turn Notifications Off" }
}

/// The width `n` header buttons take.
fn buttons_width(n: usize) -> f32 {
    n as f32 * BUTTON + n.saturating_sub(1) as f32 * BUTTON_GAP
}

/// What a duplicated pane's new pane is given once wheeld has made it.
#[derive(Clone, Debug, PartialEq)]
pub enum Duplicate {
    Agent(String),
    Terminal,
    Browser(Option<String>),
    Empty,
}

/// One button the header draws.
#[derive(Clone, Debug, PartialEq)]
pub struct HeaderButton {
    pub id: &'static str,
    pub symbol: &'static str,
    pub label: &'static str,
    pub enabled: bool,
    pub on: bool,
}

/// How long a focus request or a split's new pane waits for the layout to list it.
const PENDING_FOCUS_MS: u64 = 10_000;

/// The window that answers `server`'s `space_focused` for `space` (AppModel.focus(space:)): the
/// first of its windows whose session holds it, else the key window when it is one of them, else
/// its newest. None when no window of that server is open.
pub fn focus_target(windows: &crate::windows::Registry, server: &str, sessions: &[Session], space: &str) -> Option<String> {
    let home = crate::windows::session_holding(sessions, space).map(|s| s.id.as_str());
    windows.on(server).find(|w| home.is_some() && w.session.as_deref() == home)
        .or_else(|| windows.focused().filter(|w| w.server == server))
        .or_else(|| windows.on(server).last())
        .map(|w| w.id.clone())
}

impl Client {
    // MARK: The drag inside the space

    /// The drop the pointer at (`x`, `y`) is over in this window's grid. A card floats over the
    /// grid, so over one the drop is on the topmost card's pane there, never the grid under it.
    pub fn grid_drop_at(&self, x: f32, y: f32, pane: &str) -> Option<GridDrop> {
        let layers = self.layers();
        let (grid, cards) = layers.split_first()?;
        if let Some(card) = cards.iter().rev().find(|l| l.card.as_ref().is_some_and(|c| crate::sidebar::contains(c.frame, x, y))) {
            return grid_drop::card_drop_at(x, y, &card.leaves, pane);
        }
        grid_drop::drop_at(x, y, &grid.leaves, pane)
    }
    /// Whether `target` is a pane of `pane`'s space in another of its trees (the grid, a card, the
    /// tray), where the two can dock but never swap.
    fn in_another_tree(&self, pane: &str, target: &str) -> bool {
        let Some(home) = self.space_holding(pane).filter(|s| s.site_of(target).is_some()) else { return false };
        std::iter::once(&home.root).chain(&home.popped).chain(&home.backgrounded).find(|t| t.holds(pane)).is_some_and(|t| !t.holds(target))
    }
    /// Name where the dragged pane docks in its space, as the pointer or the debug route says.
    pub fn hover_grid_drop(&mut self, drop: Option<GridDrop>) {
        let Some(dragged) = self.pane_drag.as_ref().map(|d| d.pane.clone()) else { return };
        // Panes in two trees of one space never swap: the middle docks on the right (AppModel.hoverPaneDrag).
        let drop = drop.map(|d| if d.zone == Zone::Center && self.in_another_tree(&dragged, &d.target) { GridDrop { zone: Zone::Edge(wheel_proto::Dir::Right), ..d } } else { d });
        let Some(drag) = &mut self.pane_drag else { return };
        if drag.drop == drop {
            return;
        }
        if drop.is_some() {
            drag.away = None;
        }
        drag.drop = drop;
        let words = drag.drop.as_ref().map(|d| format!("{} {}", d.target, d.zone.label())).unwrap_or_else(|| "nothing".into());
        let pane = drag.pane.clone();
        self.log(format!("pane drag {pane}: over {words}"));
        self.publish_pane_hover();
        self.sync_sidebar_overlay();
    }
    /// The part of the grid lit while a dragged pane is over a drop zone.
    /// A pane dragged from any window to a side of a pane this window shows lights that half.
    pub fn grid_drop_highlight(&self) -> Option<Rect> {
        let (target, zone) = match self.pane_drag.as_ref().and_then(|d| d.drop.clone()) {
            Some(drop) => (drop.target, drop.zone),
            None => match super::sidebar::pane_hover()? {
                crate::sidebar::PaneAway::Beside { pane, dir, space } if self.space_id.as_deref() == Some(space.as_str()) => (pane, Zone::Edge(dir)),
                _ => return None,
            },
        };
        let (leaves, _) = self.scene();
        let target = leaves.iter().find(|p| p.leaf.id == target)?;
        Some(grid_drop::highlight(zone, target.rect))
    }
    /// Release over a drop zone: swap the two panes, or dock the dragged one beside the target.
    pub(super) fn send_grid_drop(&mut self, pane: String, drop: GridDrop) {
        self.log(format!("pane drag {pane}: dropped on {} {}", drop.target, drop.zone.label()));
        match drop.zone {
            Zone::Center => self.send_layout(|req| ClientMsg::PaneSwap { req: Some(req), pane, with: drop.target }),
            Zone::Edge(dir) => self.send_layout(|req| ClientMsg::PaneMove { req: Some(req), pane, to: MoveTarget::Beside { pane: drop.target, dir } }),
        }
    }

    // MARK: Sites

    pub(super) fn space_holding(&self, pane: &str) -> Option<&Space> {
        self.spaces.iter().find(|s| s.site_of(pane).is_some())
    }
    pub(super) fn site_of(&self, pane: &str) -> Option<PaneSite> {
        self.spaces.iter().find_map(|s| s.site_of(pane))
    }
    /// Pop Out and Background: put `pane` at `site`, or back in the grid when it is there already
    /// (AppModel.toggleSite).
    pub fn toggle_site(&mut self, pane: &str, site: PaneSite) {
        let Some(now) = self.site_of(pane) else { return };
        self.set_site(pane, if now == site { PaneSite::Grid } else { site });
    }
    /// Put `pane` at `site` outright (AppModel.setSite), returning the request sent; nothing when
    /// it is there already.
    pub fn set_site(&mut self, pane: &str, site: PaneSite) -> Option<u64> {
        let now = self.site_of(pane).filter(|now| *now != site)?;
        self.log(format!("pane {pane}: {} -> {}", now.name(), site.name()));
        let pane = pane.to_owned();
        Some(self.send_layout_req(|req| ClientMsg::PaneSetSite { req: Some(req), pane, site }))
    }

    // MARK: The chat / terminal switch

    /// The other way `leaf` can show its conversation (PaneKind.otherView): a chat for a terminal
    /// running Claude Code or Codex whose program wheeld found, the agent's own terminal for an
    /// agent pane running one; none otherwise.
    pub fn other_view(&self, leaf: &Leaf) -> Option<PaneView> {
        let switchable = |harness: &Option<String>| harness.as_deref().filter(|h| SWITCHABLE_AGENTS.contains(h)).map(str::to_owned);
        match leaf.kind.as_str() {
            "terminal" => switchable(&leaf.harness).filter(|h| self.agents.iter().any(|a| a.found && &a.name == h)).map(|_| PaneView::Agent),
            "agent" => switchable(&leaf.harness).map(|_| PaneView::Terminal),
            _ => None,
        }
    }
    /// The icon-only button floating at the top right of a pane body that has another view; none
    /// when Settings hides it. It switches as `switch_view` does.
    pub(super) fn view_float(&self, leaf: &Leaf, width: f32, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let view = self.other_view(leaf).filter(|_| crate::saved::shows_view_button())?;
        let symbol = if view == PaneView::Agent { "bubble.left.and.text.bubble.right" } else { "terminal" };
        let pane = leaf.id.clone();
        Some(div().id(gpui::ElementId::Name(format!("view-float-{pane}").into())).absolute().left(px(width - BUTTON - 10.)).top(px(TITLE + 6.)).w(px(BUTTON)).h(px(BUTTON)).rounded_md().flex().items_center().justify_center()
            .bg(gpui::rgba(0x0000_0099)).cursor_pointer().hover(|s| s.bg(gpui::rgba(0x0000_00cc))).tooltip(crate::tooltip::tip(switch_title(view)))
            .children(self.symbol(symbol, 12., crate::racks::TEXT_PRIMARY))
            .child(crate::view::recorded(&pane, "view-float", &self.controls))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.focus_pane(&pane);
                this.switch_view(&pane);
                cx.notify();
            })))
    }
    /// Show `pane`'s conversation the other way (AppModel.switchView); a refusal shows above the grid.
    pub fn switch_view(&mut self, pane: &str) {
        let Some(view) = self.space_holding(pane).and_then(|s| s.shown().find(|l| l.id == pane)).and_then(|l| self.other_view(l)) else { return };
        self.log(format!("pane {pane}: show as {view:?}"));
        let pane = pane.to_owned();
        self.send_layout(|req| ClientMsg::PaneView { req: Some(req), pane, to: Some(view) });
    }

    // MARK: The header's menu

    /// What the pane menu of a header at `level` offers (PaneMenuItems over AppModel.headerMenu):
    /// first each control the header dropped at that level or the person moved to the menu, then
    /// the four splits, every space it can move to under its session's name, the kinds it can
    /// change to, a new space, a new little window (none until wheel-ynjo.7.5, so disabled), and
    /// Close. `open_pane_menu` asks at the header's own level (`header_level`), so a control the bar
    /// is not drawing is in the menu; Split Right, Split Down and Close set to Off are left out.
    pub fn header_menu(&self, pane: &str, level: u8) -> Vec<HeaderMenuItem> {
        let item = |id: String, title: String, enabled: bool| HeaderMenuItem { id, title, enabled };
        let Some(space) = self.space_holding(pane) else { return vec![] };
        let home = Some(space.id.clone());
        let Some(leaf) = std::iter::once(&space.root).chain(&space.popped).chain(&space.backgrounded).flat_map(leaves_of).find(|l| l.id == pane).cloned() else { return vec![] };
        let kind = pane_header::kind_name(&leaf.kind);
        let known = kind != "unknown";
        let store = self.header_layout.borrow();
        let layout: &pane_header::Layout = &store;
        let browser_items = |prefix: &str| {
            let state = self.browser_state(pane);
            let can = |f: fn(&crate::native::BrowserState) -> bool| state.is_some_and(f);
            let reload = if state.is_some_and(|s| s.loading) { "Stop" } else { "Reload" };
            vec![
                item("browser:back".into(), format!("{prefix}Back"), can(|s| s.can_go_back)),
                item("browser:forward".into(), format!("{prefix}Forward"), can(|s| s.can_go_forward)),
                item("browser:reload".into(), format!("{prefix}{reload}"), true),
                item("browser:home".into(), format!("{prefix}Home"), true),
            ]
        };
        if level == BROWSER_MORE {
            // What a narrow row dropped (Forward, Reload or Stop, Home), then the actions that never fit on it.
            let mut items = if self.browser_row_narrow(pane) { browser_items("").split_off(1) } else { vec![] };
            items.push(item("browser:set-home".into(), "Set Current Page as Home".into(), self.browser_state(pane).is_some_and(|s| !s.url.is_empty())));
            items.push(item("browser:open-external".into(), "Open in Default Browser".into(), self.browser_state(pane).is_some_and(|s| s.url.starts_with("http"))));
            items.extend(self.bookmarks.get(pane).into_iter().flatten().enumerate().map(|(i, b)| item(format!("bookmark:{i}"), b.title.clone(), true)));
            return items;
        }
        let mut items = vec![];
        for control in [Control::Info, Control::Screenshot, Control::Pop, Control::Background, Control::Duplicate, Control::Zoom] {
            // The switch is always in the menu, whatever Settings says of the floating button.
            if control == Control::Duplicate
                && let Some(view) = self.other_view(&leaf)
            {
                items.push(item("switch-view".into(), switch_title(view).into(), true));
            }
            if !layout.in_menu(control, kind, level) || self.pinned_control(pane) == Some(control) {
                continue;
            }
            match control {
                Control::Info => items.push(item("info".into(), "Pane Info".into(), true)),
                Control::Screenshot => items.push(item("screenshot".into(), "Copy Pane Image".into(), true)),
                Control::Pop => items.push(item("pop".into(), "Pop out".into(), true)),
                Control::Background => items.push(item("background".into(), "Background".into(), true)),
                Control::Duplicate => items.push(item("duplicate".into(), "Duplicate".into(), true)),
                Control::Zoom => {
                    let (enabled, zoomed) = self.zoom_button(pane);
                    items.push(item("zoom".into(), if zoomed { "Unzoom Pane (⇧⌘↩)" } else { "Zoom Pane (⇧⌘↩)" }.into(), enabled));
                }
                _ => {}
            }
        }
        if leaf.kind == "agent" {
            items.push(item("agent-view".into(), agent_view_title(self.agent_views.contains(pane)).into(), true));
        }
        if known {
            for word in ["right", "left", "down", "up"] {
                let off = match word {
                    "right" => layout.is_off(Control::SplitRight),
                    "down" => layout.is_off(Control::SplitDown),
                    _ => false,
                };
                if !off {
                    items.push(item(format!("split-{word}"), format!("Split {}", capitalized(word)), true));
                }
            }
        }
        for session in &self.sessions {
            for id in &session.spaces {
                let Some(space) = self.spaces.iter().find(|s| &s.id == id) else { continue };
                let here = home.as_deref() == Some(id.as_str());
                items.push(item(format!("move-space:{id}"), format!("Move Pane to Space ▸ {} ▸ {}{}", session.name, space.name, if here { " (here)" } else { "" }), !here));
            }
        }
        if known {
            items.push(item("kind:shell".into(), "Change Type ▸ Shell".into(), leaf.kind != "terminal" || leaf.harness.is_some()));
            for agent in self.agents.iter().filter(|a| a.found) {
                let current = leaf.kind == "agent" && leaf.harness.as_deref() == Some(agent.name.as_str());
                items.push(item(format!("kind:agent:{}", agent.name), format!("Change Type ▸ {}", capitalized(&agent.name)), !current));
            }
            items.push(item("kind:browser".into(), "Change Type ▸ Browser".into(), leaf.kind != "browser"));
            items.push(item("kind:empty".into(), "Change Type ▸ Empty".into(), leaf.kind != "empty"));
        }
        // A mirror's pushes are its source's, so only the source offers the switch.
        if leaf.mirror.is_none() && self.server_has("pane_push") {
            items.push(item("push".into(), push_title(leaf.quiet).into(), true));
        }
        items.push(item("rename".into(), "Rename Pane…".into(), self.server_has("pane_rename")));
        items.push(item("move-new-space".into(), "Move Pane to New Space".into(), true));
        items.push(item("move-new-little".into(), "Move Pane to New Little Window".into(), false));
        if !layout.is_off(Control::Close) {
            items.push(item("close".into(), "Close Pane".into(), true));
        }
        items
    }
    /// Split `pane` the way the app's own Split does: the new pane takes the keyboard once created.
    pub fn split_focusing(&mut self, pane: String, dir: wheel_proto::Dir) {
        let req = self.send_layout_req(|req| ClientMsg::PaneSplit { req: Some(req), pane, dir: Some(dir), focus: false, site: None });
        self.split_reqs.insert(req);
    }
    /// A pane this window asked for takes the keyboard as soon as a layout holds it.
    pub(super) fn focus_once_placed(&mut self, pane: &str) {
        self.pending_focus = Some((None, Some(pane.to_owned()), super::settings::now_ms()));
        self.retry_pending_focus();
    }
    /// Run a pane menu item, as the menu, the header's buttons and the debug route do.
    pub fn run_header_menu(&mut self, id: &str, pane: &str) {
        self.close_pane_menu();
        let pane = pane.to_owned();
        match id {
            split if split.starts_with("split-") => {
                let Some(dir) = super::commands::dir_named(&split[6..]) else { return };
                self.split_focusing(pane, dir);
            }
            "duplicate" => self.duplicate_pane(&pane),
            "pop" => self.toggle_site(&pane, PaneSite::Popped),
            "background" => self.toggle_site(&pane, PaneSite::Backgrounded),
            "zoom" => self.toggle_zoom(&pane),
            "switch-view" => self.switch_view(&pane),
            "agent-view" => {
                if !self.agent_views.remove(&pane) {
                    self.agent_views.insert(pane);
                }
            }
            "info" => self.toggle_pane_info(&pane),
            "screenshot" => self.copy_pane_image(&pane),
            "browser:back" => self.browser_press(&pane, Press::Back),
            "browser:forward" => self.browser_press(&pane, Press::Forward),
            "browser:reload" => {
                let loading = self.browser_state(&pane).is_some_and(|s| s.loading);
                self.browser_press(&pane, if loading { Press::Stop } else { Press::Reload });
            }
            "browser:home" => self.browser_press(&pane, Press::Home),
            bookmark if bookmark.starts_with("bookmark:") => {
                let url = bookmark[9..].parse::<usize>().ok().and_then(|i| self.bookmarks.get(&pane)?.get(i)).map(|b| b.url.clone());
                if let Some(url) = url {
                    self.focus_pane(&pane);
                    self.native.browser(&pane, "open", serde_json::json!({"text": url}));
                }
            }
            "browser:open-external" => {
                if let Some(url) = self.browser_state(&pane).map(|s| s.url.clone()).filter(|u| u.starts_with("http")) {
                    self.log(format!("browser {pane}: open in default browser {url}"));
                    if !self.hidden {
                        crate::appkit::workspace::open_url_with(&url, "");
                    }
                }
            }
            "browser:set-home" => {
                if let Some(url) = self.browser_state(&pane).map(|s| s.url.clone()).filter(|u| !u.is_empty()) {
                    self.set_browser_home(&pane, &url);
                }
            }
            "close" => self.ask_close_pane(&pane),
            "rename" => self.begin_pane_rename(&pane),
            "push" => {
                let on = self.leaf(&pane).is_some_and(|l| l.quiet);
                self.log(format!("pane {pane}: push {}", if on { "on" } else { "off" }));
                self.send_layout(|req| ClientMsg::PanePush { req: Some(req), pane, on });
            }
            "kind:shell" => self.ask_set_kind(&pane, NewPaneKind::Terminal),
            "kind:browser" => self.ask_set_kind(&pane, NewPaneKind::Browser),
            "kind:empty" => self.ask_set_kind(&pane, NewPaneKind::Empty),
            "move-new-space" => self.send_layout(|req| ClientMsg::PaneMove { req: Some(req), pane, to: MoveTarget::NewSpace { name: None, focus: false } }),
            other => {
                if let Some(agent) = other.strip_prefix("kind:agent:") {
                    self.ask_start_agent(&pane, agent);
                } else if let Some(space) = other.strip_prefix("move-space:") {
                    let space = space.to_owned();
                    self.log(format!("pane {pane}: move to the end of space {space}"));
                    self.send_layout(|req| ClientMsg::PaneMove { req: Some(req), pane, to: MoveTarget::End { space } });
                }
            }
        }
    }
    /// Split `pane` right and show the same thing in the new pane: the same agent harness, a
    /// shell, or the same page. Any other kind leaves the new pane empty.
    pub fn duplicate_pane(&mut self, pane: &str) {
        let Some(leaf) = self.leaf(pane) else { return };
        let page = self.browsers.get(pane).map(|b| b.url.clone()).filter(|u| !u.is_empty()).or(leaf.url.clone());
        let copy = match (leaf.kind.as_str(), leaf.harness.clone()) {
            ("agent", Some(harness)) => Duplicate::Agent(harness),
            ("terminal", _) => Duplicate::Terminal,
            ("browser", _) => Duplicate::Browser(page),
            _ => Duplicate::Empty,
        };
        self.log(format!("pane {pane}: duplicate as {copy:?}"));
        let pane = pane.to_owned();
        let req = self.send_layout_req(|req| ClientMsg::PaneSplit { req: Some(req), pane, dir: Some(wheel_proto::Dir::Right), focus: false, site: None });
        self.split_reqs.insert(req);
        self.duplicates.insert(req, copy);
    }
    /// Run `id` when the pane's header offers it enabled, as a button or in the menu open for it
    /// (the one its ⋯ button would open when none is); false when it does not.
    pub fn choose_header_menu(&mut self, id: &str, pane: &str) -> bool {
        let level = self.pane_menu.as_ref().filter(|m| m.0 == pane).map_or_else(|| self.header_level(pane), |m| m.3);
        let button = id != "menu" && self.header_buttons_at(pane, self.header_level(pane)).iter().any(|b| b.id == id && b.enabled);
        let offered = button || self.header_menu(pane, level).iter().any(|i| i.id == id && i.enabled);
        if !offered {
            self.log(format!("pane menu {pane}: {id} not available"));
            return false;
        }
        self.log(format!("pane menu {pane}: {id}"));
        self.run_header_menu(id, pane);
        true
    }
    /// Open `pane`'s menu at the level its header draws, so it offers whatever the bar does not.
    pub fn open_pane_menu(&mut self, pane: &str, x: f32, y: f32) {
        let level = self.header_level(pane);
        self.open_pane_menu_at(pane, x, y, level);
    }
    /// Open the menu `header_menu` lists for `level`, which may be `BROWSER_MENU`.
    /// The browser row's ⋯, pressed at (`x`, `y`): its popover hangs under it, right-aligned.
    pub fn open_browser_more(&mut self, pane: &str, x: f32, y: f32) {
        if self.server_has("bookmark_ls") {
            let req = self.req();
            self.bookmark_reqs.insert(req, pane.to_owned());
            self.send(&ClientMsg::BookmarkLs { req: Some(req), pane: pane.to_owned() });
        }
        self.open_pane_menu_at(pane, x - MORE_W + 13., y + 16., BROWSER_MORE);
    }
    /// Whether `pane`'s browser row is too narrow to draw Forward, Reload and Home.
    fn browser_row_narrow(&self, pane: &str) -> bool {
        let (leaves, _) = self.scene();
        leaves.iter().find(|p| p.leaf.id == pane).is_some_and(|p| p.rect.w < crate::browser::FULL_WIDTH)
    }
    fn open_pane_menu_at(&mut self, pane: &str, x: f32, y: f32, level: u8) {
        self.close_space_menu();
        self.message_menu = None;
        self.link_menu = None;
        let h = self.pane_menu_height(pane, level);
        let x = x.min(self.win.viewport.0 - MENU_W - 4.).max(0.);
        let y = y.min(self.win.viewport.1 - h - 4.).max(0.);
        self.pane_menu = Some((pane.to_owned(), x, y, level));
        self.sync_sidebar_overlay();
    }
    pub fn close_pane_menu(&mut self) {
        if self.pane_menu.take().is_some() {
            self.sync_sidebar_overlay();
        }
    }
    pub(super) fn pane_menu_height(&self, pane: &str, level: u8) -> f32 {
        let items = self.header_menu(pane, level);
        if level == BROWSER_MORE {
            let strip = items.iter().any(|i| more_strip_glyph(&i.id).is_some());
            let marks = items.iter().any(|i| i.id.starts_with("bookmark:"));
            return items.iter().filter(|i| more_strip_glyph(&i.id).is_none()).count() as f32 * MORE_ROW_H + if strip { MORE_STRIP_H + 8. } else { 0. } + if marks { 32. } else { 0. } + 16.;
        }
        items.len() as f32 * MENU_ROW_H + 8.
    }
    /// The browser ⋯ popover: an icon strip for the navigation buttons the row dropped, then rows.
    fn browser_more_popover(&self, pane: &str, x: f32, y: f32, cx: &mut Context<Self>) -> gpui::Div {
        let items = self.header_menu(pane, BROWSER_MORE);
        let mut panel = div().absolute().left(px(x)).top(px(y)).w(px(MORE_W)).p(px(8.)).rounded_xl().bg(rgb(crate::racks::SURFACE_CONTROL)).border_1().border_color(rgb(crate::racks::LINE_DIVIDER)).flex().flex_col().gap(px(2.)).text_xs()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let strip: Vec<_> = items.iter().filter_map(|i| more_strip_glyph(&i.id).map(|g| (i, g))).collect();
        if !strip.is_empty() {
            let mut row = div().flex().gap(px(6.)).pb(px(8.)).mb(px(6.)).border_b_1().border_color(rgb(crate::racks::LINE_DIVIDER));
            for (item, glyph) in strip {
                let colour = if item.enabled { crate::racks::TEXT_PRIMARY } else { crate::racks::TEXT_TERTIARY };
                let mut cell = div().flex_1().h(px(MORE_STRIP_H)).rounded_lg().bg(rgb(crate::racks::SURFACE_SELECTED)).flex().flex_col().items_center().justify_center().gap(px(2.)).text_color(rgb(colour))
                    .child(div().text_sm().child(glyph)).child(div().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(item.title.clone()));
                if item.enabled {
                    let (id, pane) = (item.id.clone(), pane.to_owned());
                    cell = cell.cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.choose_header_menu(&id, &pane);
                        cx.notify();
                    }));
                }
                row = row.child(cell);
            }
            panel = panel.child(row);
        }
        let mut heading_drawn = false;
        for item in items.iter().filter(|i| more_strip_glyph(&i.id).is_none()) {
            if item.id.starts_with("bookmark:") && !heading_drawn {
                heading_drawn = true;
                panel = panel.child(div().h(px(1.)).my(px(4.)).bg(rgb(crate::racks::LINE_DIVIDER)))
                    .child(div().px(px(8.)).py(px(2.)).text_color(rgb(crate::racks::TEXT_TERTIARY)).child("BOOKMARKS"));
            }
            let colour = if item.enabled { crate::racks::TEXT_PRIMARY } else { crate::racks::TEXT_TERTIARY };
            let mut row = div().h(px(MORE_ROW_H)).px(px(8.)).rounded_md().flex().items_center().whitespace_nowrap().overflow_hidden().text_color(rgb(colour)).child(item.title.clone());
            if item.enabled {
                let (id, pane) = (item.id.clone(), pane.to_owned());
                row = row.cursor_pointer().hover(|s| s.bg(rgb(crate::racks::SURFACE_SELECTED))).on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.choose_header_menu(&id, &pane);
                    cx.notify();
                }));
            }
            panel = panel.child(row);
        }
        panel
    }
    /// The pane menu, anchored at the press that opened it.
    pub fn pane_menu_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (pane, x, y, level) = self.pane_menu.clone()?;
        if level == BROWSER_MORE {
            return Some(self.browser_more_popover(&pane, x, y, cx));
        }
        let mut list = div().absolute().left(px(x)).top(px(y)).w(px(MENU_W)).py(px(4.)).rounded_md().bg(rgb(crate::racks::SURFACE_CONTROL)).border_1().border_color(rgb(crate::racks::LINE_DIVIDER)).flex().flex_col().text_xs()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for item in self.header_menu(&pane, level) {
            let colour = if !item.enabled { crate::racks::TEXT_TERTIARY } else if item.id == "close" { crate::racks::STOPPED } else { crate::racks::TEXT_PRIMARY };
            let mut row = div().h(px(MENU_ROW_H)).px(px(10.)).flex().items_center().whitespace_nowrap().overflow_hidden().text_color(rgb(colour)).child(item.title.clone());
            if item.enabled {
                let (id, pane) = (item.id.clone(), pane.clone());
                row = row.cursor_pointer().hover(|s| s.bg(rgb(crate::racks::SURFACE_SELECTED))).on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.choose_header_menu(&id, &pane);
                    cx.notify();
                }));
            }
            list = list.child(row);
        }
        Some(list)
    }

    // MARK: The header's buttons

    /// The level `pane`'s header falls to for its width (PaneHeader.levels): the first whose
    /// buttons leave the title its ideal width. A pane with no bar drawn (Agents mode, or not on
    /// screen) is at the last level, so its menu offers every control the bar would hold.
    pub fn header_level(&self, pane: &str) -> u8 {
        let (leaves, _) = self.scene();
        let placed = leaves.iter().find(|p| p.leaf.id == pane).filter(|_| self.win.mode != "agents");
        placed.map_or(*pane_header::LEVELS.end(), |p| self.header_level_for(&p.leaf, p.rect.w))
    }
    /// The control a header always draws: a popped pane keeps Pop, the way back into the grid, whatever the person set it to.
    fn pinned_control(&self, pane: &str) -> Option<Control> {
        (self.site_of(pane) == Some(PaneSite::Popped)).then_some(Control::Pop)
    }
    /// The level of a header `width` points wide over `leaf`.
    pub(super) fn header_level_for(&self, leaf: &Leaf, width: f32) -> u8 {
        self.header_layout.borrow().level(pane_header::kind_name(&leaf.kind), width - 2. * HEADER_PAD - DOT, TITLE_MIN, self.pinned_control(&leaf.id), buttons_width)
    }
    /// The buttons `pane`'s header draws at `level`, left to right: the controls its kind's layout
    /// puts in the bar, the pane menu, then Close.
    pub fn header_buttons_at(&self, pane: &str, level: u8) -> Vec<HeaderButton> {
        let Some(leaf) = self.space_holding(pane).and_then(|s| s.shown().find(|l| l.id == pane)) else { return vec![] };
        let kind = pane_header::kind_name(&leaf.kind);
        let (zoom_enabled, zoomed) = self.zoom_button(pane);
        let popped = self.site_of(pane) == Some(PaneSite::Popped);
        let mut out = vec![];
        for control in self.header_layout.borrow().bar(kind, level, self.pinned_control(pane)) {
            out.push(match control {
                Control::Screenshot => HeaderButton { id: control.id(), symbol: control.symbol(), label: "Copy pane image", enabled: true, on: false },
                Control::Info => HeaderButton { id: control.id(), symbol: control.symbol(), label: "Pane info", enabled: true, on: false },
                Control::SplitRight => HeaderButton { id: control.id(), symbol: control.symbol(), label: "Split Right", enabled: true, on: false },
                Control::SplitDown => HeaderButton { id: control.id(), symbol: control.symbol(), label: "Split Down", enabled: true, on: false },
                Control::Duplicate => HeaderButton { id: control.id(), symbol: control.symbol(), label: "Duplicate", enabled: true, on: false },
                Control::Pop => HeaderButton { id: control.id(), symbol: control.symbol(), label: "Pop out", enabled: true, on: popped },
                Control::Background => HeaderButton { id: control.id(), symbol: control.symbol(), label: "Background", enabled: true, on: false },
                Control::Zoom if zoomed => HeaderButton { id: control.id(), symbol: "arrow.down.right.and.arrow.up.left", label: "Restore Pane (⇧⌘↩)", enabled: zoom_enabled, on: true },
                Control::Zoom => HeaderButton { id: control.id(), symbol: control.symbol(), label: "Maximize Pane (⇧⌘↩)", enabled: zoom_enabled, on: false },
                Control::Close => HeaderButton { id: control.id(), symbol: control.symbol(), label: "Close Pane", enabled: true, on: false },
            });
        }
        out
    }
    /// The handle: the tile and title, the only part of a header that drags its pane. Under the
    /// pointer it fills as a pill and the tile gives way to a move glyph.
    pub(super) fn pane_handle(&self, pane: &str, label: &str, tile: gpui::Div, title: gpui::AnyElement, origin: (f32, f32), cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let group = gpui::SharedString::from(format!("pane-handle-{pane}"));
        let glyph = div().absolute().inset_0().flex().items_center().justify_center().invisible().group_hover(group.clone(), |s| s.visible())
            .children(self.symbol("arrow.up.and.down.and.arrow.left.and.right", 11., crate::racks::PANE_CHROME_ICON));
        let (pane, label) = (pane.to_owned(), label.to_owned());
        // While the title is a rename field the handle drags nothing, so it shows no grab state.
        let renaming = self.rename.as_ref().is_some_and(|r| r.pane.as_deref() == Some(pane.as_str()));
        let handle = div().id(gpui::ElementId::Name(group.clone())).group(group.clone()).relative().min_w(px(0.)).h(px(BUTTON)).px(px(HANDLE_PAD)).gap(px(7.)).flex().items_center().overflow_hidden().rounded_full();
        let (handle, tile) = if renaming { (handle, tile.into_any_element()) } else {
            (handle.cursor_grab().hover(|s| s.bg(rgb(crate::racks::SURFACE_CONTROL))), div().relative().child(tile.group_hover(group, |s| s.invisible())).child(glyph).into_any_element())
        };
        handle
            .child(div().relative().flex_none().child(tile))
            .child(title)
            .child(recorded(&pane, "pane-handle", &self.controls))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, _| {
                // The Agents surface, a control-click and a one-pane card take the press at the header.
                if this.win.mode == "agents" || e.modifiers.control || this.alone_in_card(&pane) || renaming {
                    return;
                }
                let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
                this.pane_press_down(&pane, &label, x, y, (x - origin.0, y - origin.1));
            }))
    }
    /// The buttons on `pane`'s header, right of its title; each press stops before the header's
    /// own press, so a click never starts a drag.
    pub(super) fn header_buttons(&self, pane: &str, level: u8, cx: &mut Context<Self>) -> gpui::Div {
        let mut row = div().flex().items_center().gap(px(BUTTON_GAP)).flex_none();
        for button in self.header_buttons_at(pane, level) {
            let colour = if button.on { crate::racks::ACCENT } else if !button.enabled { crate::racks::LINE_DIVIDER } else { crate::racks::PANE_CHROME_ICON };
            let icon = self.symbol(button.symbol, GLYPH, colour).unwrap_or_else(|| div().text_xs().child(button.symbol).into_any_element());
            let (pane, id, enabled) = (pane.to_owned(), button.id, button.enabled);
            row = row.child(div().id(gpui::ElementId::Name(format!("hdr-{id}-{pane}").into())).w(px(BUTTON)).h(px(BUTTON)).rounded_sm().flex().items_center().justify_center().cursor_pointer()
                .hover(|s| s.bg(rgb(crate::racks::SURFACE_CONTROL))).tooltip(crate::tooltip::tip(button.label)).child(icon)
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.focus_pane(&pane);
                    if enabled {
                        this.log(format!("pane header {pane}: {id}"));
                        this.run_header_menu(id, &pane);
                    }
                    cx.notify();
                })));
        }
        row
    }
    /// Each header button's frame in window points, for `/state`.
    pub fn header_button_frames(&self, pane: &str) -> Option<Value> {
        let (leaves, _) = self.scene();
        let placed = leaves.iter().find(|p| p.leaf.id == pane)?;
        let r = placed.rect;
        // The buttons end at the header's padding and the status dot, before the pane's right edge.
        let buttons = self.header_buttons_at(pane, self.header_level_for(&placed.leaf, r.w));
        let right = r.x + r.w - HEADER_PAD - DOT;
        let left = right - buttons_width(buttons.len());
        Some(Value::Object(buttons.iter().enumerate().map(|(i, b)| {
            let x = left + i as f32 * (BUTTON + BUTTON_GAP);
            (b.id.to_owned(), serde_json::json!({"label": b.label, "frame": [x, r.y + (TITLE - BUTTON) / 2., BUTTON, BUTTON], "enabled": b.enabled, "on": b.on}))
        }).collect()))
    }
    /// Settings › General › Pane header, and its debug route: place `control` for `kind`.
    pub fn set_header_placement(&mut self, control: Control, placement: Placement) {
        self.header_layout.borrow_mut().update(|l| l.set(control, placement));
        self.log(format!("pane header: {} -> {}", control.name(), placement.name()));
        self.close_pane_menu();
    }
    pub fn reset_header_layout(&mut self) {
        self.header_layout.borrow_mut().update(|l| l.reset());
        self.log("pane header: reset".to_owned());
        self.close_pane_menu();
    }

    // MARK: Focus requests

    /// wheeld asked every client to show `space` and focus `pane` (`wheel space focus`, `wheel pane
    /// focus`, a `--focus` split): this window shows the session holding it, then the space, then
    /// focuses the pane.
    /// A space this window does not list yet waits for its layout (AppModel's `pendingShow`).
    /// True when the space showed now.
    pub fn show_requested(&mut self, space: &str, pane: Option<&str>) -> bool {
        if !self.spaces.iter().any(|s| s.id == space) {
            self.pending_focus = Some((Some(space.to_owned()), pane.map(str::to_owned), super::settings::now_ms()));
            return false;
        }
        // A request is not the person's choice: a switch to another host still waiting stays.
        let switching = self.switching_to.take();
        self.show_space_anywhere(space);
        self.switching_to = switching;
        self.log(format!("space {space} focused by a request{}", pane.map(|p| format!(", pane {p}")).unwrap_or_default()));
        if let Some(pane) = pane.filter(|p| self.space_holding(p).is_some_and(|s| s.id == space)) {
            self.focus_pane(pane);
        }
        true
    }
    /// A layout arrived: show what was waiting for it, once listed; give up after 10 s.
    pub(super) fn retry_pending_focus(&mut self) {
        let Some((space, pane, at)) = self.pending_focus.take() else { return };
        if super::settings::now_ms().saturating_sub(at) > PENDING_FOCUS_MS {
            return;
        }
        let holder = pane.as_deref().and_then(|p| self.space_holding(p)).map(|s| s.id.clone());
        match (space, holder) {
            (Some(space), _) if self.spaces.iter().any(|s| s.id == space) => {
                self.show_requested(&space, pane.as_deref());
            }
            // A split's new pane: focused where it is, when this window shows its space.
            (None, Some(home)) => {
                if self.space_id.as_deref() == Some(home.as_str()) {
                    self.focus_pane(pane.as_deref().unwrap_or_default());
                }
            }
            (space, _) => self.pending_focus = Some((space, pane, at)),
        }
    }
    /// wheeld's answers to what the header sent: a split's new pane takes the focus.
    pub fn on_pane_reply(&mut self, message: &ServerMsg) -> bool {
        match message {
            ServerMsg::Bookmarks { req, bookmarks } => {
                let Some(pane) = self.bookmark_reqs.remove(req) else { return false };
                self.bookmarks.insert(pane, bookmarks.clone());
                true
            }
            ServerMsg::Created { req, id, .. } if self.split_reqs.remove(req) => {
                match self.duplicates.remove(req) {
                    Some(Duplicate::Agent(agent)) => self.send(&ClientMsg::PaneStart { req: None, pane: id.clone(), kind: wheel_proto::StartKind::Agent, message: None, agent: Some(agent), model: None, permission_mode: None, sandbox: None, dir: None }),
                    Some(Duplicate::Terminal) => self.set_kind(id, NewPaneKind::Terminal),
                    Some(Duplicate::Browser(url)) => {
                        let pane = id.clone();
                        self.send_layout(|req| ClientMsg::PaneSetKind { files: None, req: Some(req), pane, kind: NewPaneKind::Browser, artifact: None, scope: None, url, home: None, plugin: None });
                    }
                    Some(Duplicate::Empty) | None => {}
                }
                self.focus_once_placed(id);
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::daemon::LOCAL;
    use crate::windows::{Record, Registry};

    fn session(id: &str, spaces: &[&str]) -> Session {
        Session { id: id.into(), name: id.into(), spaces: spaces.iter().map(|s| (*s).into()).collect() }
    }
    fn window(id: &str, session: &str) -> Record {
        Record { id: id.into(), session: Some(session.into()), ..Default::default() }
    }

    #[test]
    fn the_window_showing_the_session_takes_the_focus_request_else_the_key_one() {
        let sessions = [session("a", &["s1"]), session("b", &["s2"]), session("c", &["s3"])];
        let mut r = Registry { windows: vec![window("w1", "a"), window("w2", "b")], focused: Some("w1".into()), ..Default::default() };
        assert_eq!(focus_target(&r, LOCAL, &sessions, "s2").as_deref(), Some("w2"));
        assert_eq!(focus_target(&r, LOCAL, &sessions, "s1").as_deref(), Some("w1"));
        // No window shows session c: the key window shows it.
        assert_eq!(focus_target(&r, LOCAL, &sessions, "s3").as_deref(), Some("w1"));
        r.focused = None;
        assert_eq!(focus_target(&r, LOCAL, &sessions, "s3").as_deref(), Some("w2"));
        r.windows.clear();
        assert_eq!(focus_target(&r, LOCAL, &sessions, "s3"), None);
        // Another server's window never answers this one's request, even when it is key.
        r.windows.push(Record { server: "dev".into(), ..window("w3", "a") });
        r.windows.push(window("w4", "b"));
        r.focused = Some("w3".into());
        assert_eq!(focus_target(&r, LOCAL, &sessions, "s1").as_deref(), Some("w4"));
    }
}
