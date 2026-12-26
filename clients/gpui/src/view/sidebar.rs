//! The sidebar as drawn and driven: a group per host, a divider per session and a row per tab
//! (a space) with its panes' tiles stacked and its name; a press shows the tab and a press that
//! moves drags it; a right press or the row's ••• opens its menu; a pane's header dragged onto a
//! row moves the pane there; a pointer held over a row opens a preview of its grid.
use gpui::rems;
use super::*;
use super::settings::now_ms;
use crate::menu::MenuItem;
use crate::sidebar::{self, DropCard, DropLayer, DropPopover, DropWindow, PaneAway, PaneDrag, PaneTarget, Rename, Row, SpaceDrag, SpaceDropTarget};

/// What a space drag is over, as every window draws it: the window it is over draws the bar and
/// the outline, whichever window the drag started in (SpaceDrag.swift's state). The chip of a
/// measured pointer drag is a window of its own (float.rs); a drag the pointer does not drive
/// draws it in the window the chip names.
#[derive(Clone, Debug, PartialEq)]
pub struct SpaceHover {
    pub space: String,
    /// The window the drag started in, which owns this.
    pub source: String,
    pub target: Option<SpaceDropTarget>,
    /// The window the pointer is in and where in it, for the chip.
    pub chip: Option<(String, (f32, f32))>,
    /// The chip and the card follow the pointer in windows of their own.
    pub floating: bool,
}

thread_local! {
    static HOVER: RefCell<Option<SpaceHover>> = const { RefCell::new(None) };
    /// Where a pane drag in any window aims, and the window it started in.
    static PANE_HOVER: RefCell<Option<(String, PaneAway)>> = const { RefCell::new(None) };
    /// What a pane drag leaves for the app to settle, which outlives the window it started in.
    static PANE_APP: RefCell<PaneApp> = RefCell::default();
}

/// The windows a hold switched and the new space a drop waits for, held app-wide
/// (AppModel.paneHoldSwitched, pendingNewSpace): a source window that closes mid-drag leaves them
/// for `pane_window_closed`.
#[derive(Default)]
struct PaneApp {
    /// The window whose drag the list and the record belong to.
    source: Option<String>,
    /// Each window a hold switched and the space it showed before.
    switched: Vec<(String, String)>,
    pending: Option<PendingNewSpace>,
}

/// The window `window` closed: when its pane drag had switched other windows, they show what
/// they showed before (AppModel.endAway), and a new space it waited for is no longer waited for.
/// Runs with the app, since the closing window can no longer update the others.
pub fn pane_window_closed(window: &str, cx: &mut App) {
    let taken = PANE_APP.with(|a| {
        let mut a = a.borrow_mut();
        if a.source.as_deref() != Some(window) {
            return None;
        }
        a.source = None;
        a.pending = None;
        Some(std::mem::take(&mut a.switched))
    });
    let Some(switched) = taken.filter(|s| !s.is_empty()) else { return };
    cx.defer(move |cx| {
        for (window, was) in switched {
            if let Some(handle) = crate::window_handle(&window) {
                let _ = handle.update(cx, |c, _, cx| {
                    if c.put_back(&was, None) {
                        cx.notify();
                    }
                });
            }
        }
    });
}

/// Wheeld refused layout request `req`: a new space it was to make never comes
/// (AppModel.layoutError clears pendingNewSpace).
pub fn pane_layout_refused(req: u64) {
    PANE_APP.with(|a| {
        let mut a = a.borrow_mut();
        if a.pending.as_ref().is_some_and(|p| p.req == Some(req)) {
            a.pending = None;
        }
    });
}

/// Where the pane drag in progress in any window aims.
pub fn pane_hover() -> Option<PaneAway> {
    PANE_HOVER.with(|h| h.borrow().as_ref().map(|(_, a)| a.clone()))
}

/// A pane drag's state outside its own grid (PaneMove.swift's paneHold*, paneDragShown,
/// pendingNewSpace).
#[derive(Default)]
pub struct PaneOut {
    /// Every window and the popover, measured when the pointer drag started and again after a
    /// hold switched a window.
    pub world: Option<DragWorld>,
    /// The tab or row the pointer is over (window, space), and the one whose timer runs.
    want: Option<(String, String)>,
    hold: Option<(String, String)>,
    hold_gen: u64,
    /// A cancel waits for the next turn to put the windows back.
    restore: bool,
}

/// A new space `pane_move` is about to make and where it goes once wheeld reports it: the first
/// space other than `home` that holds `pane`, within `PENDING_MS`.
#[derive(Clone, Debug)]
struct PendingNewSpace {
    pane: String,
    home: Option<String>,
    /// The window whose session takes it.
    window: String,
    /// It opens in a little window, grown from a card centred on this screen point when there is one.
    little: Option<Option<(f32, f32)>>,
    at: u64,
    /// The `pane_move` request that makes it, once sent.
    req: Option<u64>,
}
const PENDING_MS: u64 = 10_000;

/// The space drag in progress in any window, if one is.
pub fn space_hover() -> Option<SpaceHover> {
    HOVER.with(|h| h.borrow().clone())
}

/// The windows and the popover as a space drag meets them, measured when it starts (SpaceDrag's
/// frozen frames): screen points from the main screen's top left.
#[derive(Clone, Debug, PartialEq)]
pub struct DragWorld {
    /// This window's content origin on screen: a pointer at (x, y) here is at origin + (x, y).
    pub origin: (f32, f32),
    /// The main windows front to back.
    pub windows: Vec<DropWindow>,
    pub popover: Option<DropPopover>,
}

/// The insertion bar's colour, in the sidebar and among the tabs.
const ACCENT: u32 = crate::racks::ACCENT;
const CARD_BG: u32 = crate::racks::SURFACE_SHEET;
const CARD_BORDER: u32 = crate::racks::LINE_HAIRLINE;
const DIM: u32 = crate::racks::TEXT_SECONDARY;
const RED: u32 = crate::racks::STOPPED;
const ORANGE: u32 = crate::racks::NEEDS_YOU;
/// A warning triangle holding an up arrow: the machine must be updated before it opens.
pub(super) const BLOCKED_ICON: &str = "triangle-arrow-up";

impl Client {
    /// The sidebar's rectangle: the window's left edge, from the top over the title row's height down to the bottom row.
    pub fn sidebar_rect(&self) -> Rect {
        Rect { x: 0., y: 0., w: self.win.sidebar_width, h: (self.win.viewport.1 - BOTTOM).max(0.) }
    }
    /// What the sidebar lists: every connected host, in the order the app knows them, each with its
    /// sessions and their tabs. This window's host is read from the window's own layout.
    fn sidebar_sections(&self) -> Vec<sidebar::Section> {
        let here = self.server().to_owned();
        let groups = crate::directory::groups();
        let folded = |host: &str, sessions: &mut dyn Iterator<Item = &String>| sessions.filter(|s| self.win.sidebar_collapsed.contains(&sidebar::session_fold_key(host, s))).cloned().collect();
        let mine = sidebar::Section {
            folded: folded(&here, &mut self.sessions.iter().map(|s| &s.id)),
            host: here.clone(),
            here: true,
            collapsed: self.win.sidebar_collapsed.contains(&here),
            sessions: self.sessions.iter().map(|s| (s.id.clone(), s.spaces.iter().filter(|id| self.spaces.iter().any(|sp| &sp.id == *id)).cloned().collect())).collect(),
        };
        let other = |g: &crate::directory::Group| sidebar::Section {
            host: g.key.clone(),
            here: false,
            collapsed: self.win.sidebar_collapsed.contains(&g.key),
            folded: folded(&g.key, &mut g.tabs.iter().map(|(s, _)| s)),
            sessions: g.tabs.iter().map(|(session, tabs)| (session.clone(), tabs.iter().map(|t| t.id.clone()).collect())).collect(),
        };
        let listed = groups.iter().any(|g| g.key == here);
        let mut mine = Some(mine);
        let mut sections: Vec<_> = if listed { vec![] } else { mine.take().into_iter().collect() };
        sections.extend(groups.iter().map(|g| if g.key == here { mine.take().unwrap_or_else(|| unreachable!("one group per host")) } else { other(g) }));
        sections
    }
    /// What the filter holds; empty while it is closed.
    fn sidebar_query(&self) -> &str {
        self.win.sidebar_filter.as_ref().map_or("", |f| f.query.as_str())
    }
    /// The sections the filter leaves.
    fn shown_sections(&self) -> Vec<sidebar::Section> {
        let groups = crate::directory::groups();
        sidebar::filtered(self.sidebar_sections(), self.sidebar_query(), |host| host_name(&groups, host), |host, session| self.sidebar_session_name(host, session), |host, space| {
            if host == self.server() {
                self.spaces.iter().find(|s| s.id == space).map(|s| crate::directory::Tab::of(s).name)
            } else {
                away_tab(&groups, host, space).map(|t| t.name.clone())
            }.unwrap_or_default()
        })
    }
    /// The filter's button: open the field, or give an open one the keyboard.
    pub fn open_sidebar_filter(&mut self) {
        self.press("sidebar filter".into());
        self.cancel_rename();
        self.win.sidebar_filter.get_or_insert_with(Default::default).typing = true;
    }
    /// The filter's ✕.
    pub fn close_sidebar_filter(&mut self) {
        self.win.sidebar_filter = None;
        self.win.sidebar_scroll = 0.;
    }
    pub(super) fn filter_sidebar(&mut self, query: String) {
        if let Some(f) = self.win.sidebar_filter.as_mut() {
            f.query = query;
            self.win.sidebar_scroll = 0.;
        }
    }
    /// The keyboard leaves the filter: an empty one closes, any other keeps filtering.
    pub(super) fn leave_sidebar_filter(&mut self) {
        match self.win.sidebar_filter.as_mut() {
            Some(f) if f.query.is_empty() => self.win.sidebar_filter = None,
            Some(f) => f.typing = false,
            None => {}
        }
    }
    /// Escape closes the ••• menu or the filter being typed in; Return keeps what it filters.
    pub(super) fn sidebar_key(&mut self, key: &str, command: bool) -> bool {
        if key == "escape" && self.sidebar_more_rect().is_some() {
            self.sidebar_more = false;
            return true;
        }
        if !self.sidebar_shown() || !self.win.sidebar_filter.as_ref().is_some_and(|f| f.typing) {
            return false;
        }
        match key {
            "escape" => self.close_sidebar_filter(),
            "enter" => self.leave_sidebar_filter(),
            // Up, Down and Tab never reach the focused pane under the field.
            _ => return !command,
        }
        true
    }
    /// A press outside the ••• menu closes it, and one outside the filter's row takes the keyboard from it.
    pub(super) fn sidebar_press_outside(&mut self, x: f32, y: f32) -> bool {
        let mut changed = false;
        let on_more = sidebar::top(self.sidebar_rect()).more;
        if self.sidebar_more_rect().is_some_and(|r| !sidebar::contains(r, x, y) && !sidebar::contains(on_more, x, y)) {
            self.sidebar_more = false;
            changed = true;
        }
        if self.win.sidebar_filter.as_ref().is_some_and(|f| f.typing) && !sidebar::contains(sidebar::foot(self.sidebar_rect(), true).filter, x, y) {
            self.leave_sidebar_filter();
            changed = true;
        }
        changed
    }
    /// The ••• button.
    pub fn toggle_sidebar_more(&mut self) {
        self.press("sidebar more".into());
        self.sidebar_more = !self.sidebar_more;
    }
    pub fn run_sidebar_more(&mut self, id: &str) {
        self.sidebar_more = false;
        self.press_title(&match id {
            "palette" => header::Hit::Palette,
            _ => header::Hit::NewSpace,
        });
    }
    /// Where the open ••• menu is.
    pub(super) fn sidebar_more_rect(&self) -> Option<Rect> {
        let r = self.sidebar_rect();
        (self.sidebar_more && self.sidebar_shown() && sidebar::top(r).collapsed).then(|| sidebar::more_menu(r))
    }
    pub(super) fn sidebar_more_menu(&mut self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let at = self.sidebar_more_rect()?;
        let mut list = div().absolute().left(px(at.x)).top(px(at.y)).w(px(at.w)).h(px(at.h)).py(px(4.)).rounded(px(MORE_MENU_RADIUS)).occlude()
            .bg(rgb(crate::racks::SURFACE_CONTROL)).border_1().border_color(rgb(CARD_BORDER)).flex().flex_col().text_sm();
        for (id, title) in sidebar::MORE_ITEMS {
            // New Space is inert like the + it stands for.
            let live = id == "palette" || self.link == Link::Up;
            let icon = match id {
                "palette" => Some(div().text_color(rgb(crate::racks::TEXT_SECONDARY)).child("⌘").into_any_element()),
                _ => self.symbol("plus", 13., if live { crate::racks::TEXT_SECONDARY } else { crate::racks::TEXT_TERTIARY }).map(|s| s.into_any_element()),
            };
            let mut item = div().h(px(sidebar::MENU_ROW_H)).px(px(10.)).flex().items_center().gap(px(8.))
                .child(div().w(px(16.)).flex().justify_center().children(icon))
                .child(title);
            item = if live {
                item.cursor_pointer().hover(|s| s.bg(rgb(crate::racks::SURFACE_RAISED)))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.run_sidebar_more(id);
                        cx.notify();
                    }))
            } else {
                item.text_color(rgb(crate::racks::TEXT_TERTIARY))
            };
            list = list.child(item);
        }
        Some(list)
    }
    pub(super) fn sidebar_layout(&self) -> sidebar::Layout {
        let sections = self.shown_sections();
        let r = self.sidebar_rect();
        let content = sidebar::layout(&sections, r, 0.).content;
        sidebar::layout(&sections, r, self.win.sidebar_scroll.clamp(0., sidebar::max_scroll(content, r)))
    }
    /// Draw the sidebar's symbols into the cache once, with the window's first frame: AppKit draws
    /// each the first time it is asked for, which cost the frame that first showed the sidebar 50 ms.
    pub(super) fn warm_sidebar_symbols(&mut self) {
        if self.sidebar_warm {
            return;
        }
        self.sidebar_warm = true;
        for (name, size, colour) in [("sidebar.left", 14., crate::racks::TEXT_SECONDARY), ("laptopcomputer", 14., crate::racks::TEXT_SECONDARY), ("laptopcomputer", 14., crate::racks::TEXT_TERTIARY),
            ("server.rack", 14., crate::racks::TEXT_SECONDARY), ("server.rack", 14., crate::racks::TEXT_TERTIARY), ("plus.rectangle.on.rectangle", 14., crate::racks::TEXT_SECONDARY), ("plus.circle", 13., crate::racks::TEXT_SECONDARY)] {
            drop(self.symbol(name, size, colour));
        }
    }
    /// Scroll the sidebar's list by `dy` points (positive moves the list up), kept inside its range.
    pub fn scroll_sidebar(&mut self, dy: f32) {
        let r = self.sidebar_rect();
        let content = sidebar::layout(&self.shown_sections(), r, 0.).content;
        self.win.sidebar_scroll = (self.win.sidebar_scroll + dy).clamp(0., sidebar::max_scroll(content, r));
    }
    /// The tab rows of this window's host, as drawn.
    pub fn sidebar_rows(&self) -> Vec<Row> {
        self.sidebar_layout().rows
    }
    /// Where a space's row or chip is, for a check that presses it.
    pub fn space_hit_rect(&self, space: &str) -> Option<Rect> {
        self.sidebar_shown().then(|| self.sidebar_rows().into_iter().find(|r| r.id == space).map(|r| r.rect)).flatten()
    }
    /// The area the grid is placed in: under the title row, or right of the sidebar and up to the
    /// window's top while the sidebar is open, since the row then holds nothing (Rex's layout).
    pub fn grid_area(&self) -> Rect {
        if self.is_little() {
            return self.little_grid_area();
        }
        // The panes sit a pane gap in from the window's edges (D-Main).
        let inset = crate::racks::desktop::PANE_GAP;
        // With the sidebar, each pane's title line centres on the row the traffic lights sit in, as Rex's do.
        let (left, top) = if self.sidebar_shown() { (self.win.sidebar_width + sidebar::GAP, (HEADER - TITLE) / 2.) } else { (inset, HEADER) };
        Rect { x: left, y: top, w: (self.win.viewport.0 - left - inset).max(0.), h: (self.win.viewport.1 - top - BOTTOM).max(0.) }
    }
    /// Whether the sidebar draws: the person's choice, in Spaces mode only (ADR-0064).
    pub fn sidebar_shown(&self) -> bool {
        self.win.sidebar_open && self.win.mode == "spaces"
    }
    pub fn set_sidebar(&mut self, open: bool) {
        if self.win.sidebar_open != open {
            self.win.sidebar_open = open;
            self.win.sidebar_filter = None;
            self.sidebar_more = false;
            self.log(format!("sidebar: {}", if open { "shown" } else { "hidden" }));
            self.cancel_space_drag(false);
            self.cancel_pane_drag();
            self.close_space_menu();
            self.close_preview();
        }
    }
    /// Fold `host`'s sessions under its heading, or unfold them.
    pub fn fold_host(&mut self, host: &str) {
        let folded = !self.win.sidebar_collapsed.remove(host);
        if folded {
            self.win.sidebar_collapsed.insert(host.to_owned());
        }
        self.press(format!("sidebar {} {host}", if folded { "fold" } else { "unfold" }));
        self.publish();
    }
    /// Fold `session` of `host` to its divider, or unfold it.
    pub fn fold_session(&mut self, host: &str, session: &str) {
        let key = sidebar::session_fold_key(host, session);
        let folded = !self.win.sidebar_collapsed.remove(&key);
        if folded {
            self.win.sidebar_collapsed.insert(key);
        }
        self.press(format!("sidebar {} {host}:{session}", if folded { "fold" } else { "unfold" }));
        self.publish();
    }
    /// The sidebar's New Tab on a session's divider: the session shows and the new-space palette opens.
    pub fn sidebar_new_tab(&mut self, host: &str, session: &str) {
        self.press(format!("sidebar new-tab {host}:{session}"));
        self.run_session_menu("new-tab", host.to_owned(), session.to_owned());
    }
    pub fn toggle_sidebar(&mut self) {
        self.set_sidebar(!self.win.sidebar_open);
    }
    pub fn space_name(&self, id: &str) -> Option<String> {
        self.spaces.iter().find(|s| s.id == id).map(|s| s.name.clone())
    }
    fn session_ids(&self) -> Vec<String> {
        self.session_spaces().iter().map(|s| s.id.clone()).collect()
    }

    // MARK: Presses and drags

    /// A press on a space's row: the space shows at once, as a sidebar selects, and a press that
    /// then moves `DRAG_DISTANCE` drags it.
    pub fn space_press_down(&mut self, space: &str, x: f32, y: f32) {
        if self.space_drag.is_some() {
            return;
        }
        self.press(format!("space row {space} at ({x:.0},{y:.0})"));
        self.metrics.borrow_mut().pressed(space);
        self.close_space_menu();
        if self.rename.as_ref().is_some_and(|r| r.space != space || r.pane.is_some()) {
            self.cancel_rename();
        }
        self.show_space_anywhere(space);
        self.space_press = Some((space.to_owned(), x, y));
    }
    /// A press on a session's divider, which may become a session drag.
    pub fn session_press_down(&mut self, host: &str, session: &str, x: f32, y: f32) {
        if self.session_drag.is_none() && self.space_drag.is_none() {
            self.session_press = Some((host.to_owned(), session.to_owned(), x, y));
        }
    }
    /// `host`'s sessions, in the order its wheeld holds them.
    fn host_sessions(&self, host: &str) -> Vec<String> {
        if host == self.server() {
            return self.sessions.iter().map(|s| s.id.clone()).collect();
        }
        crate::directory::groups().into_iter().find(|g| g.key == host).map(|g| g.sessions.into_iter().map(|(id, _)| id).collect()).unwrap_or_default()
    }
    /// The slot a session held at (`x`, `y`) would take, counted in its host's list as it stands.
    fn move_session_drag(&mut self, x: f32, y: f32) {
        let Some((host, ..)) = &self.session_drag else { return };
        let index = sidebar::session_drop_index(&self.sidebar_layout(), self.sidebar_rect(), host, x, y);
        if let Some((.., at)) = &mut self.session_drag {
            *at = index;
        }
    }
    /// Release: the session takes the slot the pointer is over, on the wheeld that holds it.
    pub fn end_session_drag(&mut self) {
        let Some((host, session, at)) = self.session_drag.take() else { return };
        let Some(index) = at else {
            self.log(format!("session drag {host}:{session}: dropped nowhere"));
            return;
        };
        let held = self.host_sessions(&host);
        if sidebar::bar_index(index, &held, &session).is_none() {
            return;
        }
        let index = sidebar::move_index(index, &held, &session);
        self.log(format!("session drag {host}:{session}: dropped at {index}"));
        self.reorder_session(host, session, index);
    }
    /// Put `session` of `host` at `index` among its sessions, on the wheeld that holds it.
    pub(super) fn reorder_session(&mut self, host: String, session: String, index: usize) {
        if host == self.server() {
            self.send_layout(|req| ClientMsg::SessionReorder { req: Some(req), session, index });
        } else {
            crate::directory::ask(crate::directory::Ask::Reorder { server: host, session, index });
        }
    }
    /// One place up or down, as the session's menu moves it.
    pub(super) fn step_session(&mut self, host: String, session: String, up: bool) {
        let Some(i) = self.host_sessions(&host).iter().position(|s| *s == session) else { return };
        let index = if up { i.saturating_sub(1) } else { i + 1 };
        self.reorder_session(host, session, index);
    }
    /// The bar's slot while a session is dragged, none where the drop changes nothing.
    fn session_drag_bar(&self) -> Option<(&str, usize)> {
        let (host, session, index) = self.session_drag.as_ref()?;
        sidebar::bar_index((*index)?, &self.host_sessions(host), session).map(|i| (host.as_str(), i))
    }
    /// A press on a pane's header, which may become a pane drag.
    pub fn pane_press_down(&mut self, pane: &str, label: &str, x: f32, y: f32, grab: (f32, f32)) {
        if self.pane_drag.is_none() {
            self.pane_press = Some((pane.to_owned(), label.to_owned(), x, y, grab));
        }
    }
    /// The pointer moved to (`x`, `y`): a held press becomes a drag, a drag finds its target, and
    /// the row under the pointer is the one the preview follows.
    pub fn pointer_moved(&mut self, x: f32, y: f32, pressed: bool) {
        // A release GPUI never saw (a native view took it) leaves no press armed.
        if !pressed {
            self.space_press = None;
            self.pane_press = None;
            self.session_press = None;
            self.session_drag = None;
        }
        if let Some((host, session, px0, py0)) = self.session_press.clone()
            && self.session_drag.is_none()
            && self.win.sidebar_filter.is_none()
            && ((x - px0).powi(2) + (y - py0).powi(2)).sqrt() >= sidebar::DRAG_DISTANCE
        {
            self.session_press = None;
            self.log(format!("session drag {host}:{session}: started"));
            self.session_drag = Some((host, session, None));
        }
        if self.session_drag.is_some() {
            self.move_session_drag(x, y);
        }
        if let Some((space, px0, py0)) = self.space_press.clone()
            && self.space_drag.is_none()
            && self.win.sidebar_filter.is_none()
            && ((x - px0).powi(2) + (y - py0).powi(2)).sqrt() >= sidebar::DRAG_DISTANCE
        {
            self.begin_space_drag(&space, true, (x, y));
        }
        if let Some((pane, label, px0, py0, grab)) = self.pane_press.clone()
            && self.pane_drag.is_none()
            && ((x - px0).powi(2) + (y - py0).powi(2)).sqrt() >= sidebar::DRAG_DISTANCE
        {
            self.begin_pane_drag(&pane, &label, (x, y), grab, true);
        }
        if self.space_drag.is_some() {
            self.move_space_drag(x, y);
        }
        if self.pane_drag.is_some() {
            self.move_pane_drag(x, y);
        }
        let over = if self.sidebar_shown() && self.space_drag.is_none() && self.session_drag.is_none() && self.pane_drag.is_none() && self.space_menu.is_none() && self.rename.is_none() {
            sidebar::space_at(&self.sidebar_rows(), self.sidebar_rect(), x, y).map(|r| r.id.clone())
        } else {
            None
        };
        self.row_hover(over);
    }
    /// The button came up: a drag drops, a press that never moved is over.
    pub fn pointer_up(&mut self, cx: &mut App) {
        self.space_press = None;
        self.pane_press = None;
        self.session_press = None;
        self.end_session_drag();
        if self.space_drag.as_ref().is_some_and(|d| d.by_pointer) {
            self.end_space_drag(cx);
        }
        if self.pane_drag.is_some() {
            self.end_pane_drag(cx);
        }
    }
    pub fn begin_space_drag(&mut self, space: &str, by_pointer: bool, at: (f32, f32)) {
        if self.space_drag.is_some() || !self.spaces.iter().any(|s| s.id == space) {
            return;
        }
        self.close_preview();
        self.space_drag = Some(SpaceDrag { space: space.to_owned(), by_pointer, target: None, at, screen: None, chip: Some((self.window_id.clone(), at)) });
        self.space_drag_world = None;
        self.log(format!("space drag {space}: started"));
        self.publish_space_hover();
    }
    /// Measure every main window and the popover for the drag that just started: this window,
    /// each other main window front to back (the pane host's order; windows off screen after them,
    /// newest first), and the popover's cards. Little windows are never targets.
    pub(super) fn measure_space_drag(&mut self, cx: &App) {
        if self.space_drag.is_none() || self.space_drag_world.is_some() {
            return;
        }
        let world = self.measure_world(cx);
        self.log(format!("space drag: {} windows, popover {}, this window at {:.0},{:.0}", world.windows.iter().filter(|w| !w.little).count(), if world.popover.is_some() { "open" } else { "closed" }, world.origin.0, world.origin.1));
        self.space_drag_world = Some(world);
    }
    /// Every window front to back, little ones included, and the popover, as a drag meets them.
    fn measure_world(&self, cx: &App) -> DragWorld {
        let me = self.window_id.clone();
        let frame_of = |native: &Native| -> Option<((f32, f32), i64, bool)> {
            let placed = crate::appkit::window::frame(native.ns_view())?;
            Some(((placed.frame[0] as f32, placed.frame[1] as f32), placed.order as i64, placed.visible))
        };
        let drop_window = |c: &Client, origin: (f32, f32)| {
            let mut w = c.drop_window(origin);
            w.frame = Rect { x: origin.0, y: origin.1, w: c.win.viewport.0, h: c.win.viewport.1 };
            w
        };
        let newest = |id: &str| id.rsplit('-').next().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0);
        // A hidden app's windows are never on screen; the check's windows count all the same.
        let counts = |visible: bool| visible || self.hidden;
        let (origin, order, _) = frame_of(&self.native).unwrap_or(((0., 0.), -1, true));
        let mut found: Vec<(i64, u64, DropWindow)> = vec![(order, newest(&me), drop_window(self, origin))];
        for (id, handle) in crate::window_handles() {
            if id == me {
                continue;
            }
            let Ok(c) = handle.read(cx) else { continue };
            if let Some((at, order, visible)) = frame_of(&c.native)
                && counts(visible)
            {
                found.push((order, newest(&id), drop_window(c, at)));
            }
        }
        found.sort_by_key(|(order, n, _)| if *order >= 0 { (0, *order as u64) } else { (1, u64::MAX - n) });
        let popover = crate::view::menu_bar().and_then(|m| m.read(cx).drop_popover(cx));
        DragWorld { origin, windows: found.into_iter().map(|(_, _, w)| w).collect(), popover }
    }
    /// This window as a drop meets it, its content's top left at `origin` on screen: its sidebar
    /// and rows while it shows them, else its tab strip and every tab, and its grid's panes
    /// (DropWindow). A little window is a frame only.
    pub(super) fn drop_window(&self, origin: (f32, f32)) -> DropWindow {
        let at = |r: Rect| Rect { x: r.x + origin.0, y: r.y + origin.1, w: r.w, h: r.h };
        if self.is_little() {
            return DropWindow { id: self.window_id.clone(), frame: Rect { x: origin.0, y: origin.1, w: f32::MAX, h: f32::MAX }, sidebar: None, rows: vec![], lists: vec![], elsewhere: vec![], list: Rect { x: 0., y: 0., w: 0., h: 0. }, little: true, spaces: vec![], shown: self.space_id.clone(), layers: vec![] };
        }
        let placed = self.sidebar_shown().then(|| self.sidebar_layout());
        let layers = self.layers().into_iter().map(|l| DropLayer { card: l.card.map(|c| at(c.frame)), panes: l.leaves.iter().map(|p| (p.leaf.id.clone(), at(p.rect))).collect() }).collect();
        DropWindow {
            little: false,
            spaces: placed.as_ref().map_or_else(|| self.session_ids(), |p| p.rows.iter().map(|r| r.id.clone()).collect()),
            shown: self.space_id.clone().filter(|_| !self.space_away()),
            layers,
            id: self.window_id.clone(),
            frame: Rect { x: origin.0, y: origin.1, w: f32::MAX, h: f32::MAX },
            sidebar: self.sidebar_shown().then(|| at(self.sidebar_rect())),
            rows: placed.as_ref().map_or_else(Vec::new, |p| p.rows.iter().map(|r| at(r.rect)).collect()),
            // A filtered list has no true position to insert at: a drop there only moves the tab to the window.
            lists: placed.as_ref().filter(|_| self.sidebar_query().is_empty()).map_or_else(Vec::new, |p| p.lists.iter().map(|l| DropCard { frame: at(l.frame), rows: l.rows.iter().map(|r| at(*r)).collect(), ..l.clone() }).collect()),
            elsewhere: placed.as_ref().map_or_else(Vec::new, |p| p.elsewhere.iter().map(|r| at(*r)).collect()),
            list: at(sidebar::list_rect(self.sidebar_rect())),
        }
    }
    pub fn move_space_drag(&mut self, x: f32, y: f32) {
        let me = self.window_id.clone();
        let (target, screen, chip) = match &self.space_drag_world {
            Some(world) => {
                let (gx, gy) = (world.origin.0 + x, world.origin.1 + y);
                let under = world.windows.iter().find(|w| sidebar::contains(w.frame, gx, gy)).map(|w| (w.id.clone(), (gx - w.frame.x, gy - w.frame.y)));
                (sidebar::space_target(gx, gy, &world.windows, world.popover.as_ref()), Some((gx, gy)), under)
            }
            // Measured nowhere yet (the debug route): this window is the only one.
            None => {
                let mine = self.drop_window((0., 0.));
                (sidebar::space_target(x, y, &[mine], None), None, Some((me, (x, y))))
            }
        };
        if let Some(drag) = &mut self.space_drag {
            drag.at = (x, y);
            drag.screen = screen;
            drag.chip = chip;
        }
        self.hover_space_drag(Some(target));
    }
    /// Name the target directly, as the debug route does without a pointer.
    pub fn hover_space_drag(&mut self, target: Option<SpaceDropTarget>) {
        let Some(drag) = &mut self.space_drag else { return };
        if drag.target != target {
            drag.target = target;
            let (space, words) = (drag.space.clone(), drag.target.as_ref().map(describe_target).unwrap_or_else(|| "nothing".into()));
            self.log(format!("space drag {space}: over {words}"));
        }
        self.publish_space_hover();
    }
    /// Write this window's drag where every window reads it; the next draw redraws the others.
    fn publish_space_hover(&mut self) {
        let me = self.window_id.clone();
        let next = self.space_drag.as_ref().map(|d| SpaceHover { space: d.space.clone(), source: me.clone(), target: d.target.clone(), chip: d.chip.clone(), floating: d.by_pointer && d.screen.is_some() });
        let changed = HOVER.with(|h| {
            let mut h = h.borrow_mut();
            // Another window's drag is that window's to end.
            if next.is_none() && h.as_ref().is_some_and(|held| held.source != me) {
                return false;
            }
            let changed = *h != next;
            *h = next;
            changed
        });
        self.space_hover_changed |= changed;
    }
    /// The other windows redraw after this one's drag moved over or off them.
    pub(super) fn refresh_for_space_hover(&mut self, cx: &mut App) {
        self.settle_pane_out(cx);
        if std::mem::take(&mut self.space_hover_changed) {
            crate::refresh_other_windows(cx, &self.window_id);
        }
        let want = self.float_want();
        super::float::set(&self.window_id, want, self.hidden, cx);
    }
    /// What this window's drag draws outside its windows: over the desktop the space's preview
    /// card, elsewhere the chip, once the pointer drives it and the windows are measured.
    fn float_want(&self) -> super::float::Want {
        use super::float::Want;
        if let Some(d) = self.pane_drag.as_ref().filter(|d| d.by_pointer)
            && let Some(at) = d.screen
        {
            let name = if d.away == Some(PaneAway::Desktop) { format!("{} → new little window", d.label) } else { d.label.clone() };
            return Want::Chip { name, at };
        }
        let Some(drag) = self.space_drag.as_ref().filter(|d| d.by_pointer) else { return Want::Nothing };
        let Some(at) = drag.screen else { return Want::Nothing };
        let name = self.space_name(&drag.space).unwrap_or_else(|| drag.space.clone());
        if drag.target == Some(SpaceDropTarget::Desktop) {
            let (mut leaves, mut dividers) = (vec![], vec![]);
            if let Some(info) = self.spaces.iter().find(|s| s.id == drag.space) {
                place(&info.root, super::float::card_grid(), &HashMap::new(), &mut leaves, &mut dividers);
            }
            Want::Card { name, panes: leaves.into_iter().map(|p| p.rect).collect(), at }
        } else {
            Want::Chip { name, at }
        }
    }
    /// Release: put the space where the pointer is. The layout changes once wheeld answers.
    pub fn end_space_drag(&mut self, cx: &mut App) {
        let Some(drag) = self.space_drag.take() else { return };
        self.space_press = None;
        self.space_drag_world = None;
        self.publish_space_hover();
        self.refresh_for_space_hover(cx);
        let Some(target) = drag.target else {
            self.log(format!("space drag {}: released over nothing", drag.space));
            return;
        };
        self.log(format!("space drag {}: dropped on {}", drag.space, describe_target(&target)));
        let space = drag.space;
        match target {
            SpaceDropTarget::Sidebar { window, session, index } => self.place_dragged(&space, &window, session, Some(index), cx),
            SpaceDropTarget::Window(window) => self.place_dragged(&space, &window, None, None, cx),
            SpaceDropTarget::Card { session, index } => {
                let held = self.sessions.iter().find(|s| s.id == session).map(|s| s.spaces.clone()).unwrap_or_default();
                if let Some(index) = sidebar::drop_move(Some(index), &held, &space) {
                    self.send_layout(|req| ClientMsg::SessionMove { req: Some(req), space, session, index });
                }
            }
            SpaceDropTarget::Desktop => self.drop_on_desktop(&space, drag.screen, cx),
            SpaceDropTarget::Nothing => {}
        }
    }
    /// A drop on `window`'s sidebar at `index` of session `into`, or on its body (the end of the
    /// session it shows): the space moves there, and the window shows it once wheeld's layout
    /// holds it (AppModel.place(_:in:at:)).
    fn place_dragged(&mut self, space: &str, window: &str, into: Option<String>, index: Option<usize>, cx: &mut App) {
        let other = if window == self.window_id {
            None
        } else {
            // A window that closed since the drag measured it takes nothing.
            let Some(handle) = crate::window_handle(window) else {
                self.log(format!("space drag {space}: window {window} closed during the drag"));
                return;
            };
            Some(handle)
        };
        let session = into.or_else(|| match other {
            Some(handle) => handle.read(cx).ok().and_then(|c| c.session_id.clone()),
            None => self.session_id.clone(),
        });
        let Some(session) = session else {
            self.log(format!("space drag {space}: window {window} shows no session"));
            return;
        };
        let held = self.sessions.iter().find(|s| s.id == session).map(|s| s.spaces.clone()).unwrap_or_default();
        if let Some(index) = sidebar::drop_move(index, &held, space) {
            let space = space.to_owned();
            self.send_layout(|req| ClientMsg::SessionMove { req: Some(req), space, session: session.clone(), index });
        }
        if let Some(handle) = other {
            let space = space.to_owned();
            let _ = handle.update(cx, |c, _, cx| {
                c.select_session(&session);
                c.show_when_listed(space);
                cx.notify();
            });
            crate::bring_front(cx, handle);
        } else if self.session_id.as_deref() != Some(session.as_str()) {
            self.select_session(&session);
            self.show_when_listed(space.to_owned());
        }
    }
    /// A drop on no window: the space opens in a little window centred on the drop, or moves its
    /// open one there; a space no session holds opens in a window of its own (endSpaceDrag's `.desktop`).
    fn drop_on_desktop(&mut self, space: &str, at: Option<(f32, f32)>, cx: &mut App) {
        let Some(id) = self.open_little(space, cx) else {
            let holder = crate::windows::session_holding(&self.sessions, space).map(|s| s.id.clone());
            match holder {
                Some(session) => match crate::new_window(cx, self.endpoint.clone(), self.hidden, Some(session), Some(space.to_owned()), None) {
                    Ok(_) => self.log(format!("space drag {space}: torn off into a window of its own")),
                    Err(e) => self.log(format!("space drag {space}: no window opened: {e:#}")),
                },
                None => self.log(format!("space drag {space}: no session holds it; nothing opened")),
            }
            return;
        };
        if let Some(at) = at {
            self.grow_little(&id, at, cx);
        }
    }
    /// Little window `id` grows from the preview card centred on (`x`, `y`) on screen, to its
    /// place centred on the card (openLittle(for:from:)).
    fn grow_little(&mut self, id: &str, (x, y): (f32, f32), cx: &mut App) {
        let Some(handle) = crate::window_handle(id) else { return };
        let card = sidebar::card_frame(x, y);
        let (ox, oy) = sidebar::little_origin(card.x + card.w / 2., card.y + card.h / 2., super::little::SIZE);
        // Reduce Motion, or the hidden check, puts the window there with no animation.
        let still = crate::appkit::motion::on(cx) || self.hidden;
        let from = [card.x, card.y, card.w, card.h].map(f64::from);
        let moved = handle.read(cx).is_ok_and(|c| crate::appkit::window::grow(c.native.ns_view(), from, [f64::from(ox), f64::from(oy)], still));
        self.log(format!("little window {id} grown from the card at {:.0},{:.0} to {ox:.0},{oy:.0} for the drop at {x:.0},{y:.0}: {moved}", card.x, card.y));
    }
    pub fn cancel_space_drag(&mut self, escape: bool) {
        self.space_press = None;
        self.session_press = None;
        self.session_drag = None;
        self.space_drag_world = None;
        if let Some(drag) = self.space_drag.take() {
            self.log(format!("space drag {}: cancelled{}", drag.space, if escape { " by escape" } else { "" }));
        }
        self.publish_space_hover();
    }
    /// The insertion bar's place in this window's sidebar while a drag in any window aims at it, as
    /// (session, index): none beside the dragged row itself.
    pub fn space_drag_insertion(&self) -> Option<(String, usize)> {
        let hover = space_hover()?;
        match hover.target? {
            SpaceDropTarget::Sidebar { window, session, index } if window == self.window_id => {
                let session = session.or_else(|| self.session_id.clone())?;
                let held = self.sidebar_layout().lists.into_iter().find(|l| l.session == session)?.spaces;
                sidebar::bar_index(index, &held, &hover.space).map(|i| (session, i))
            }
            _ => None,
        }
    }
    /// A drag in any window aims at this window's body: the window is outlined.
    pub fn space_drag_outlined(&self) -> bool {
        space_hover().and_then(|h| h.target).is_some_and(|t| t == SpaceDropTarget::Window(self.window_id.clone()))
    }
    pub fn space_drag_hint(&self) -> Option<String> {
        let drag = self.space_drag.as_ref()?;
        let name = self.space_name(&drag.space).unwrap_or_else(|| drag.space.clone());
        let session_name = |id: &str| self.sessions.iter().find(|s| s.id == id).map(|s| s.name.clone()).unwrap_or_else(|| id.to_owned());
        let window_title = |id: &str| crate::windows::with(|r| r.get(id).map(|w| crate::windows::title(w, &self.spaces))).unwrap_or_else(|| "Wheel".into());
        Some(sidebar::space_hint(drag.target.as_ref()?, &name, session_name, window_title))
    }
    /// While a space is held, every pointer move and the release reach this window wherever the
    /// pointer is, outside the window too, and nothing under the pointer hears them meanwhile.
    pub(super) fn space_drag_capture(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        (self.space_drag.as_ref().is_some_and(|d| d.by_pointer) || self.pane_drag.as_ref().is_some_and(|d| d.by_pointer)).then_some(())?;
        let (moves, ups) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(canvas(|_, _, _| {}, move |_, _, window, _| {
            let moves = moves.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    let _ = moves.update(cx, |this, cx| this.window_mouse_move(e, cx));
                    cx.stop_propagation();
                }
            });
            let ups = ups.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture && e.button == MouseButton::Left {
                    let _ = ups.update(cx, |this, cx| this.window_mouse_up(e, cx));
                    cx.stop_propagation();
                }
            });
        }).absolute().size_0())
    }

    pub fn begin_pane_drag(&mut self, pane: &str, label: &str, at: (f32, f32), grab: (f32, f32), by_pointer: bool) {
        if self.pane_drag.is_some() {
            return;
        }
        self.close_preview();
        self.pane_drag = Some(PaneDrag { pane: pane.to_owned(), label: label.to_owned(), away: None, drop: None, at, grab, by_pointer, screen: None });
        self.pane_out.world = None;
        // A new drag supersedes a new space an earlier drop still waits for.
        PANE_APP.with(|a| a.borrow_mut().pending = None);
        self.log(format!("pane drag {pane}: started"));
    }
    /// Measure every window for the pointer drag that just started, or again after a hold
    /// switched one.
    pub(super) fn measure_pane_drag(&mut self, cx: &App) {
        if !self.pane_drag.as_ref().is_some_and(|d| d.by_pointer) {
            return;
        }
        let world = self.measure_world(cx);
        self.log(format!("pane drag: {} windows, popover {}, this window at {:.0},{:.0}", world.windows.iter().filter(|w| !w.little).count(), if world.popover.is_some() { "open" } else { "closed" }, world.origin.0, world.origin.1));
        self.pane_out.world = Some(world);
    }
    /// The pointer at (`x`, `y`) in this window: what is under it in any window, or the desktop
    /// (AppModel.movePaneDrag). Over this window's grid showing the pane's space, its drop zones.
    pub fn move_pane_drag(&mut self, x: f32, y: f32) {
        let Some(pane) = self.pane_drag.as_ref().map(|d| d.pane.clone()) else { return };
        let home = self.space_holding(&pane).map(|s| s.id.clone());
        let (target, screen) = match &self.pane_out.world {
            Some(world) => {
                let (gx, gy) = (world.origin.0 + x, world.origin.1 + y);
                (sidebar::pane_target(gx, gy, &world.windows, world.popover.as_ref(), &pane, home.as_deref()), Some((gx, gy)))
            }
            // Measured nowhere yet: this window is the only one, and past it is nothing.
            None => match sidebar::pane_target(x, y, &[self.drop_window((0., 0.))], None, &pane, home.as_deref()) {
                PaneTarget::Away(PaneAway::Desktop, _) => (PaneTarget::Nothing, None),
                t => (t, None),
            },
        };
        if let Some(drag) = &mut self.pane_drag {
            drag.at = (x, y);
            drag.screen = screen;
        }
        match target {
            PaneTarget::Away(away, hold) => {
                self.hover_grid_drop(None);
                self.hover_pane_drag(Some(away));
                self.pane_out.want = hold;
            }
            PaneTarget::Home(window) if window == self.window_id => {
                let drop = self.grid_drop_at(x, y, &pane);
                self.hover_pane_drag(None);
                self.hover_grid_drop(drop);
                self.pane_out.want = None;
            }
            _ => {
                self.hover_pane_drag(None);
                self.hover_grid_drop(None);
                self.pane_out.want = None;
            }
        }
    }
    /// Name where the pane lands outside its space directly, as the debug route does: over a
    /// space's end the window whose session holds it is the one a hold switches.
    pub fn name_pane_away(&mut self, away: Option<PaneAway>) {
        self.pane_out.want = match &away {
            Some(PaneAway::End(space)) => crate::windows::with(|r| r.window_holding(self.endpoint.server(), space, &self.sessions).map(|w| (w.id.clone(), space.clone()))),
            _ => None,
        };
        self.hover_pane_drag(away);
    }
    pub fn hover_pane_drag(&mut self, away: Option<PaneAway>) {
        let Some(drag) = &mut self.pane_drag else { return };
        if drag.away != away {
            if away.is_some() {
                drag.drop = None;
            }
            drag.away = away;
            let (pane, words) = (drag.pane.clone(), drag.away.as_ref().map(describe_away).unwrap_or_else(|| "nothing".into()));
            self.log(format!("pane drag {pane}: over {words}"));
        }
        self.publish_pane_hover();
    }
    /// Write where this window's pane drag aims where every window reads it.
    pub(super) fn publish_pane_hover(&mut self) {
        let me = self.window_id.clone();
        let next = self.pane_drag.as_ref().and_then(|d| d.away.clone()).map(|a| (me.clone(), a));
        let changed = PANE_HOVER.with(|h| {
            let mut h = h.borrow_mut();
            if next.is_none() && h.as_ref().is_some_and(|(source, _)| *source != me) {
                return false;
            }
            let changed = *h != next;
            *h = next;
            changed
        });
        self.space_hover_changed |= changed;
    }
    /// The tab or row under the pointer changed: holding over it `HOLD_SECONDS` shows its space in
    /// its window, unless that window shows it already (AppModel.armHold).
    pub(super) fn arm_pane_hold(&mut self, cx: &mut Context<Self>) {
        if self.pane_out.want == self.pane_out.hold {
            return;
        }
        self.pane_out.hold = self.pane_out.want.clone();
        self.pane_out.hold_gen += 1;
        let Some((window, space)) = self.pane_out.hold.clone() else { return };
        if self.shown_in(&window, cx).as_deref() == Some(space.as_str()) {
            return;
        }
        let generation = self.pane_out.hold_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs_f64(sidebar::HOLD_SECONDS)).await;
            let _ = this.update(cx, |this, cx| this.show_held(generation, cx));
        }).detach();
    }
    /// The space `window` shows.
    fn shown_in(&self, window: &str, cx: &App) -> Option<String> {
        if window == self.window_id {
            return self.space_id.clone();
        }
        crate::window_handle(window).and_then(|h| h.read(cx).ok().and_then(|c| c.space_id().map(str::to_owned)))
    }
    /// `window` shows `space`.
    fn show_in(&mut self, window: &str, space: &str, cx: &mut App) {
        if window == self.window_id {
            self.show_space_anywhere(space);
        } else if let Some(handle) = crate::window_handle(window) {
            let _ = handle.update(cx, |c, _, cx| {
                c.show_space_anywhere(space);
                cx.notify();
            });
        }
    }
    /// The hold ran its time with the pane still over the tab: the window shows that space
    /// (AppModel.showHeld), and the windows are measured again.
    fn show_held(&mut self, generation: u64, cx: &mut Context<Self>) {
        if self.pane_out.hold_gen != generation {
            return;
        }
        let Some((window, space)) = self.pane_out.hold.clone() else { return };
        if !matches!(self.pane_drag.as_ref().and_then(|d| d.away.as_ref()), Some(PaneAway::End(s)) if *s == space) {
            return;
        }
        let Some(was) = self.shown_in(&window, cx).filter(|w| *w != space) else { return };
        PANE_APP.with(|a| {
            let mut a = a.borrow_mut();
            a.source = Some(self.window_id.clone());
            if !a.switched.iter().any(|(w, _)| *w == window) {
                a.switched.push((window.clone(), was));
            }
        });
        self.log(format!("pane drag: held over space {space} for {} s; window {window} shows it", sidebar::HOLD_SECONDS));
        self.show_in(&window, &space, cx);
        if self.pane_out.world.is_some() {
            self.measure_pane_drag(cx);
        }
        cx.notify();
    }
    /// The drag is over: stop waiting and, unless a window shows the space the pane landed in,
    /// put back what each window a hold switched showed (AppModel.endAway).
    fn end_away(&mut self, landed: Option<&str>, cx: &mut App) {
        self.pane_out.want = None;
        self.pane_out.hold = None;
        self.pane_out.hold_gen += 1;
        self.pane_out.world = None;
        self.pane_out.restore = false;
        let switched = PANE_APP.with(|a| std::mem::take(&mut a.borrow_mut().switched));
        for (window, was) in switched {
            let put_back = if window == self.window_id {
                self.put_back(&was, landed)
            } else {
                crate::window_handle(&window).and_then(|h| h.update(cx, |c, _, cx| {
                    let done = c.put_back(&was, landed);
                    cx.notify();
                    done
                }).ok()).unwrap_or(false)
            };
            if put_back {
                self.log(format!("pane drag: window {window} shows {was} again"));
            }
        }
    }
    /// This window shows `was` again unless the pane landed in the space it shows; whether it did.
    fn put_back(&mut self, was: &str, landed: Option<&str>) -> bool {
        if !self.spaces.iter().any(|s| s.id == was) || self.space_id.as_deref() == landed {
            return false;
        }
        self.show_space_anywhere(was);
        true
    }
    /// What a pane drag leaves for a turn with the app at hand: a cancel puts the windows back,
    /// and a new space the drop asked for goes where the drop was once wheeld reports it.
    fn settle_pane_out(&mut self, cx: &mut App) {
        let me = self.window_id.clone();
        if self.pane_drag.is_none() && self.pane_out.restore {
            self.pane_out.restore = false;
            cx.defer(move |cx| if let Some(h) = crate::window_handle(&me) {
                let _ = h.update(cx, |c, _, cx| {
                    c.end_away(None, cx);
                    cx.notify();
                });
            });
            return;
        }
        let Some(pending) = PANE_APP.with(|a| { let a = a.borrow(); a.pending.clone().filter(|_| a.source.as_deref() == Some(me.as_str())) }) else { return };
        if settings::now_ms().saturating_sub(pending.at) > PENDING_MS {
            self.log(format!("pane drag {}: wheeld reported no new space for it", pending.pane));
            PANE_APP.with(|a| a.borrow_mut().pending = None);
            return;
        }
        let Some(space) = self.space_holding(&pending.pane).map(|s| s.id.clone()).filter(|s| Some(s) != pending.home.as_ref()) else { return };
        PANE_APP.with(|a| a.borrow_mut().pending = None);
        cx.defer(move |cx| if let Some(h) = crate::window_handle(&me) {
            let _ = h.update(cx, |c, _, cx| {
                c.place_new_space(&space, &pending, cx);
                cx.notify();
            });
        });
    }
    /// The new space a drop made shows in its window, moved into that window's session first when
    /// another session holds it, and opens in a little window too for a drop on the desktop
    /// (AppModel.reconcileWindows).
    fn place_new_space(&mut self, space: &str, pending: &PendingNewSpace, cx: &mut App) {
        self.log(format!("pane drag {}: new space {space} for window {}{}", pending.pane, pending.window, if pending.little.is_some() { ", in a little window" } else { "" }));
        if pending.window == self.window_id {
            self.select_space(space);
        } else {
            self.place_dragged(space, &pending.window, None, None, cx);
        }
        if let Some(at) = pending.little
            && let Some(id) = self.open_little(space, cx)
            && let Some(at) = at
        {
            self.grow_little(&id, at, cx);
        }
    }
    /// Release: dock beside a pane, move to a space's end or into a new space (AppModel.dropAway).
    pub fn end_pane_drag(&mut self, cx: &mut App) {
        let Some(drag) = self.pane_drag.take() else { return };
        self.pane_press = None;
        self.publish_pane_hover();
        self.sync_sidebar_overlay();
        let pane = drag.pane;
        if let Some(drop) = drag.drop {
            let here = self.space_id.clone();
            self.end_away(here.as_deref(), cx);
            return self.send_grid_drop(pane, drop);
        }
        let Some(away) = drag.away else {
            self.end_away(None, cx);
            self.log(format!("pane drag {pane}: released over nothing"));
            return;
        };
        self.log(format!("pane drag {pane}: dropped on {}", describe_away(&away)));
        let to = match away {
            PaneAway::Beside { pane: target, dir, space } => {
                self.end_away(Some(&space), cx);
                wheel_proto::MoveTarget::Beside { pane: target, dir }
            }
            PaneAway::End(space) => {
                self.end_away(Some(&space), cx);
                wheel_proto::MoveTarget::End { space: space.clone() }
            }
            PaneAway::NewSpace(window) => {
                self.end_away(None, cx);
                self.expect_new_space(&pane, window, None);
                wheel_proto::MoveTarget::NewSpace { name: None, focus: false }
            }
            PaneAway::Desktop => {
                self.end_away(None, cx);
                self.expect_new_space(&pane, self.window_id.clone(), Some(drag.screen));
                wheel_proto::MoveTarget::NewSpace { name: None, focus: false }
            }
        };
        let req = self.send_layout_req(|req| ClientMsg::PaneMove { req: Some(req), pane, to });
        PANE_APP.with(|a| {
            if let Some(p) = a.borrow_mut().pending.as_mut() {
                p.req = Some(req);
            }
        });
    }
    fn expect_new_space(&mut self, pane: &str, window: String, little: Option<Option<(f32, f32)>>) {
        let home = self.space_holding(pane).map(|s| s.id.clone());
        let pending = PendingNewSpace { pane: pane.to_owned(), home, window, little, at: settings::now_ms(), req: None };
        PANE_APP.with(|a| {
            let mut a = a.borrow_mut();
            a.source = Some(self.window_id.clone());
            a.pending = Some(pending);
        });
    }
    pub fn cancel_pane_drag(&mut self) {
        self.pane_press = None;
        if let Some(drag) = self.pane_drag.take() {
            self.log(format!("pane drag {}: cancelled", drag.pane));
            self.publish_pane_hover();
            // No timer fires after a cancel; the windows a hold switched go back on the next turn.
            self.pane_out.want = None;
            self.pane_out.hold = None;
            self.pane_out.hold_gen += 1;
            self.pane_out.world = None;
            self.pane_out.restore = true;
            self.sync_sidebar_overlay();
        }
    }
    pub fn pane_drag_hint(&self) -> Option<String> {
        let drag = self.pane_drag.as_ref()?;
        if let Some(drop) = &drag.drop {
            return Some(crate::grid_drop::hint(drop, &drag.pane));
        }
        let window_title = |id: &str| crate::windows::with(|r| r.get(id).map(|w| crate::windows::title(w, &self.spaces))).unwrap_or_else(|| "Wheel".into());
        Some(sidebar::pane_hint(drag.away.as_ref()?, &drag.label, |id| self.space_name(id), window_title))
    }
    /// Whether a pane dragged in any window is over `space`'s row or tab, which draws outlined.
    pub(super) fn pane_is_over(&self, space: &str) -> bool {
        matches!(pane_hover(), Some(PaneAway::End(s)) if s == space)
    }
    /// Whether a pane dragged in any window is over this window's sidebar room or tab strip.
    pub(super) fn pane_is_over_new_space(&self) -> bool {
        matches!(pane_hover(), Some(PaneAway::NewSpace(w)) if w == self.window_id)
    }
    /// A pane's name for the chip that follows the pointer (AppModel.paneLabel).
    pub fn pane_label(&self, leaf: &Leaf) -> String {
        let (word, capitalize) = Self::pane_label_source(leaf);
        // A title the agent took from a message reads its links as their chips do.
        if leaf.name.is_none() && leaf.title.is_some() {
            return self.link_chips.named(word);
        }
        let mut c = word.chars();
        match c.next() {
            Some(first) if capitalize => first.to_uppercase().collect::<String>() + c.as_str(),
            _ => word.to_owned(),
        }
    }
    /// The one value `pane_label` reads, borrowed, and whether it is shown capitalized.
    pub(super) fn pane_label_source(leaf: &Leaf) -> (&str, bool) {
        if let Some(named) = leaf.name.as_ref().or(leaf.title.as_ref()) {
            return (named, false);
        }
        match leaf.kind.as_str() {
            "terminal" => ("Terminal", false),
            "agent" => (leaf.harness.as_deref().unwrap_or("agent"), true),
            "web" | "plugin" => (&leaf.label, false),
            "browser" => ("Browser", false),
            "empty" => (crate::tray::NEW_PANE, false),
            "settings" => ("Settings", false),
            _ => (&leaf.id, false),
        }
    }

    // MARK: The menu

    pub fn space_menu_items(&self, space: &str) -> Vec<MenuItem> {
        if let Some((kind, target)) = space.split_once(':') {
            return self.keyed_menu_items(kind, target);
        }
        let home = crate::windows::session_holding(&self.sessions, space);
        let sessions: Vec<(String, String)> = self.sessions.iter().map(|s| (s.id.clone(), s.name.clone())).collect();
        sidebar::menu(home.map(|s| s.id.as_str()), &sessions, home.map(|s| s.spaces.as_slice()).unwrap_or(&[]), self.little_showing(space).is_some())
    }
    pub fn open_space_menu(&mut self, space: &str, x: f32, y: f32) {
        if self.space_menu_items(space).is_empty() {
            return;
        }
        self.close_preview();
        // The menu stays inside the window: it is moved up when it would run off the bottom.
        let h = self.menu_height(space);
        let y = y.min(self.win.viewport.1 - h - 4.).max(0.);
        self.pane_menu = None;
        self.message_menu = None;
        self.link_menu = None;
        self.menu_sub = None;
        self.space_menu = Some((space.to_owned(), x, y));
        self.sync_sidebar_overlay();
    }
    /// The menu's height as drawn: its rows, a line per section break, the padding.
    fn menu_height(&self, space: &str) -> f32 {
        crate::menu::height(&self.space_menu_items(space), sidebar::MENU_ROW_H)
    }
    pub fn close_space_menu(&mut self) {
        self.menu_sub = None;
        if self.space_menu.take().is_some() {
            self.sync_sidebar_overlay();
        }
    }
    /// Show the open menu's submenu `sub` (none closes it): the space menu's or the pane menu's.
    pub(super) fn show_menu_sub(&mut self, sub: Option<String>) {
        if self.menu_sub != sub {
            self.menu_sub = sub;
            self.sync_sidebar_overlay();
        }
    }
    /// Move `space` one place left or right among its session's spaces (a tab menu's Move Left and Move Right).
    pub(super) fn move_space_step(&mut self, space: &str, left: bool) {
        let Some(home) = crate::windows::session_holding(&self.sessions, space).cloned() else { return };
        let Some(i) = home.spaces.iter().position(|s| s == space) else { return };
        let Some(index) = (if left { i.checked_sub(1) } else { Some(i + 1).filter(|n| *n < home.spaces.len()) }) else { return };
        let space = space.to_owned();
        self.send_layout(|req| ClientMsg::SessionMove { req: Some(req), space, session: home.id, index: Some(index) });
    }
    /// Run a space menu item, as the menu and the debug route do (AppModel.runSpaceMenu).
    pub fn run_space_menu(&mut self, id: &str, space: &str, cx: &mut App) {
        let at = self.space_menu.as_ref().map_or((0., 0.), |(_, x, y)| (*x, *y));
        if let Some((kind, target)) = space.split_once(':') {
            if !self.keyed_menu_items(kind, target).iter().any(|i| i.id == id && i.enabled) {
                self.log(format!("menu {space}: {id} not available"));
                return;
            }
            self.log(format!("menu {space}: {id}"));
            self.close_space_menu();
            return self.run_keyed_menu(id, kind, target, at, cx);
        }
        let Some(info) = self.spaces.iter().find(|s| s.id == space).cloned() else { return self.close_space_menu() };
        // A tab menu's Move and Close are the sidebar menu's.
        let items = self.space_menu_items(space);
        let Some(item) = crate::menu::find(&items, id).filter(|i| i.enabled) else {
            self.log(format!("space menu {space}: {id} not available"));
            return self.close_space_menu();
        };
        // A row that opens a submenu shows it, opening the menu under its row first when it is not open.
        if item.opens() {
            if self.space_menu.as_ref().is_none_or(|m| m.0 != space) {
                let under = self.space_hit_rect(space).map(|r| (r.x + 20., r.y + r.h)).unwrap_or_default();
                self.open_space_menu(space, under.0, under.1);
            }
            self.log(format!("space menu {space}: {id} ▸"));
            return self.show_menu_sub(Some(id.to_owned()));
        }
        self.close_space_menu();
        self.log(format!("space menu {space}: {id}"));
        let space_id = space.to_owned();
        match id {
            "new-session" => {
                let taken: Vec<&str> = self.sessions.iter().map(|s| s.name.as_str()).collect();
                let name = header::session_name(&taken);
                let req = self.req();
                self.layout_reqs.insert(req);
                self.space_for_new_session = Some((req, space_id));
                self.send(&ClientMsg::SessionNew { req: Some(req), name, dir: None });
            }
            "little" => {
                self.open_little(space, cx);
            }
            "rename" => self.begin_rename(space),
            "new-pane" => {
                // The space's focused pane while it is shown, else its first.
                let first = leaves_of(&info.root).first().map(|l| l.id.clone());
                let pane = self.focus.current.clone().filter(|p| self.space_id.as_deref() == Some(space) && leaves_of(&info.root).iter().any(|l| &l.id == p)).or(first);
                if let Some(pane) = pane {
                    self.send_layout(|req| ClientMsg::PaneSplit { req: Some(req), pane, dir: None, focus: false, site: None });
                }
            }
            "close-others" => self.ask_close_other_spaces(space),
            "close" => self.ask_close_space(space),
            other => {
                if let Some(session) = other.strip_prefix("session:") {
                    let session = session.to_owned();
                    self.send_layout(|req| ClientMsg::SessionMove { req: Some(req), space: space_id, session, index: None });
                }
            }
        }
    }
    /// Close every space the window holds but `space`, after asking (askCloseOtherSpaces).
    fn ask_close_other_spaces(&mut self, space: &str) {
        let held = crate::windows::session_holding(&self.sessions, space).map(|s| s.spaces.clone()).unwrap_or_default();
        let others: Vec<String> = held.into_iter().filter(|id| id != space).collect();
        if others.is_empty() {
            return;
        }
        let panes = crate::layout::panes_in(&self.spaces, &others);
        let count = if others.len() == 1 { "1 other space".to_owned() } else { format!("{} other spaces", others.len()) };
        let button = if others.len() == 1 { "Close Other Space" } else { "Close Other Spaces" };
        self.ask_ending(panes, &format!("Did you mean to close {count} in this window?"), button, Pending::CloseSpaces(others));
    }

    // MARK: Renaming

    pub fn begin_rename(&mut self, space: &str) {
        let Some(name) = self.space_name(space) else { return };
        self.close_space_menu();
        // One name field at a time: the window's or a session's goes.
        self.cancel_name_edit();
        self.leave_sidebar_filter();
        self.rename = Some(Rename { space: space.to_owned(), pane: None, draft: name, error: None, req: None });
    }
    /// Edit `pane`'s name in its header, starting from the name it shows.
    pub fn begin_pane_rename(&mut self, pane: &str) {
        let Some(space) = self.space_holding(pane).map(|s| s.id.clone()) else { return };
        let Some(leaf) = self.leaf(pane) else { return };
        self.close_pane_menu();
        self.cancel_name_edit();
        self.leave_sidebar_filter();
        let draft = leaf.name.clone().or(leaf.title.clone()).unwrap_or_default();
        self.rename = Some(Rename { space, pane: Some(pane.to_owned()), draft, error: None, req: None });
    }
    /// The pane whose name is being edited.
    pub fn renaming_pane(&self) -> Option<&str> {
        self.rename.as_ref().and_then(|r| r.pane.as_deref())
    }
    pub fn cancel_rename(&mut self) {
        self.rename = None;
    }
    /// Return commits, Escape cancels, the field's input takes the edits; false when no rename is up.
    pub fn rename_key(&mut self, key: &str, command: bool) -> bool {
        if self.rename.is_none() {
            return false;
        }
        match key {
            "escape" => self.cancel_rename(),
            "enter" => self.commit_rename(),
            _ => return !command,
        }
        true
    }
    /// Send the draft as the space's name, or show why it cannot be sent (AppModel.renameSpace).
    pub fn commit_rename(&mut self) {
        let Some(rename) = self.rename.clone() else { return };
        // One request at a time: a second Return waits for the first answer.
        if rename.req.is_some() {
            return;
        }
        match sidebar::rename_check(&rename.draft, self.link == Link::Up, rename.pane.is_some()) {
            Err(why) => self.rename.as_mut().unwrap().error = Some(why),
            Ok(name) if rename.pane.is_some() => {
                let pane = rename.pane.clone().unwrap();
                let leaf = self.leaf(&pane);
                let held = leaf.as_ref().and_then(|l| l.name.clone()).unwrap_or_default();
                // The draft starts from the title; sent unchanged it would pin the title as a name.
                let title = leaf.and_then(|l| l.title).unwrap_or_default();
                if held == name || (held.is_empty() && name == title) {
                    self.rename = None;
                    return;
                }
                let req = self.req();
                let rename = self.rename.as_mut().unwrap();
                rename.error = None;
                rename.req = Some(req);
                self.log_local(format!("rename pane {pane} to {name:?}"));
                self.send(&ClientMsg::PaneRename { req: Some(req), pane, name });
            }
            Ok(name) => {
                let space = rename.space.clone();
                if self.space_name(&space).as_deref() == Some(name.as_str()) {
                    self.rename = None;
                    return;
                }
                let req = self.req();
                let rename = self.rename.as_mut().unwrap();
                rename.error = None;
                rename.req = Some(req);
                self.log_local(format!("rename space {space} to {name}"));
                self.send(&ClientMsg::SpaceRename { req: Some(req), space, name });
            }
        }
    }
    /// The answers the sidebar waits on: a rename's, and the session made for Move to New Session.
    pub fn on_sidebar_reply(&mut self, message: &ServerMsg) -> bool {
        match message {
            ServerMsg::Ok { req } if self.rename.as_ref().and_then(|r| r.req) == Some(*req) => {
                self.rename = None;
                true
            }
            ServerMsg::Error { req: Some(req), message, .. } if self.rename.as_ref().and_then(|r| r.req) == Some(*req) => {
                let rename = self.rename.as_mut().unwrap();
                rename.req = None;
                rename.error = Some(message.clone());
                true
            }
            ServerMsg::Created { req, id, .. } if self.space_for_new_session.as_ref().map(|(r, _)| r) == Some(req) => {
                self.layout_reqs.remove(req);
                let (_, space) = self.space_for_new_session.take().unwrap();
                let session = id.clone();
                self.send_layout(|req| ClientMsg::SessionMove { req: Some(req), space, session, index: None });
                true
            }
            _ => false,
        }
    }

    // MARK: The hover preview

    /// The row under the pointer changed: the preview opens after `PREVIEW_OPEN_MS` over a row
    /// (at once when another row's is open), and closes `PREVIEW_CLOSE_MS` after leaving.
    pub fn row_hover(&mut self, space: Option<String>) {
        let now = now_ms();
        match space {
            Some(space) => {
                if self.hover.as_ref().map(|(s, _)| s) != Some(&space) {
                    self.hover = Some((space, now));
                }
                self.preview_leave = None;
            }
            None => {
                if self.hover.take().is_some() && self.preview.is_some() {
                    self.preview_leave = Some(now);
                }
            }
        }
    }
    /// Advance the preview's timers; called each render and from the redraw timer.
    pub fn tick_preview(&mut self, cx: &mut Context<Self>) {
        let now = now_ms();
        // A previewed space whose tab left the sidebar takes its card and its hole with it.
        if self.preview.as_ref().is_some_and(|p| !self.sidebar_rows().iter().any(|r| &r.id == p)) {
            self.close_preview();
        }
        if let Some((space, since)) = self.hover.clone() {
            let delay = if self.preview.is_some() { 0 } else { sidebar::PREVIEW_OPEN_MS };
            if now >= since + delay {
                if self.preview.as_deref() != Some(space.as_str()) {
                    self.open_preview(&space);
                }
            } else {
                self.redraw_in(since + delay - now, cx);
            }
        }
        if let Some(left) = self.preview_leave {
            if now >= left + sidebar::PREVIEW_CLOSE_MS {
                self.preview_leave = None;
                self.close_preview();
            } else {
                self.redraw_in(left + sidebar::PREVIEW_CLOSE_MS - now, cx);
            }
        }
    }
    pub fn open_preview(&mut self, space: &str) {
        if !self.spaces.iter().any(|s| s.id == space) {
            return;
        }
        self.preview = Some(space.to_owned());
        self.log(format!("preview: opened {space}"));
        self.sync_sidebar_overlay();
    }
    pub fn close_preview(&mut self) {
        self.hover = None;
        self.preview_leave = None;
        if let Some(was) = self.preview.take() {
            self.log(format!("preview: closed (was {was})"));
            self.sync_sidebar_overlay();
        }
    }
    /// Where the preview card is drawn: right of the sidebar, level with its row, kept inside the window.
    pub fn preview_rect(&self) -> Option<Rect> {
        let space = self.preview.as_ref()?;
        let row = self.sidebar_rows().into_iter().find(|r| &r.id == space)?;
        let tray = self.spaces.iter().find(|s| &s.id == space).is_some_and(|s| !s.backgrounded.is_empty());
        let h = sidebar::preview_height(tray);
        let y = row.rect.y.min(self.win.viewport.1 - BOTTOM - h).max(HEADER);
        Some(Rect { x: self.win.sidebar_width + sidebar::GAP, y, w: sidebar::PREVIEW_W, h })
    }
    /// The last thing a pane shows, as one line (AppModel.lastLine): an agent's last reply, message
    /// or tool call, the last line of a terminal, a browser's address, a web pane's artifact.
    pub fn last_line(&self, leaf: &Leaf) -> Option<String> {
        fn last(text: &str) -> Option<String> {
            text.lines().map(str::trim).rfind(|l| !l.is_empty()).map(str::to_owned)
        }
        match leaf.kind.as_str() {
            "agent" => {
                let t = self.transcripts.get(leaf.agent.as_deref()?)?;
                t.rows.iter().rev().find_map(|row| match &row.kind {
                    Kind::Reply(text) => last(text),
                    Kind::User { text, .. } => last(text).map(|l| format!("> {l}")),
                    Kind::Tool { title, .. } => Some(title.clone()),
                    _ => None,
                })
            }
            "terminal" => self.terms.texts.get(leaf.term.as_deref()?).and_then(|t| last(t)),
            "browser" => leaf.url.clone(),
            "web" | "plugin" => Some(leaf.label.clone()),
            _ => None,
        }
    }
    /// What the preview shows, for the state query: (pane, kind, status rank, last line).
    pub fn preview_panes(&self, space: &str) -> Vec<(String, String, Option<&'static str>, Option<String>)> {
        self.spaces.iter().find(|s| s.id == space).map(|s| leaves_of(&s.root).into_iter()
            .map(|l| (l.id.clone(), l.kind.clone(), l.status.as_ref().map(status::rank), self.last_line(l))).collect()).unwrap_or_default()
    }
    /// Where the open footer menu was drawn in the last frame; none while no menu is open.
    pub(super) fn footer_menu_rect(&self) -> Option<Rect> {
        let (agent, option) = self.menu.as_ref()?;
        let id = format!("menu:{option}");
        self.controls.borrow().iter().find(|c| &c.agent == agent && c.id == id).map(|c| Rect {
            x: f32::from(c.bounds.origin.x), y: f32::from(c.bounds.origin.y), w: f32::from(c.bounds.size.width), h: f32::from(c.bounds.size.height),
        })
    }
    /// The pane host's hole for the menu or the preview, which sit over the grid's native views.
    pub(super) fn sync_sidebar_overlay(&mut self) {
        if self.command_palette.is_some() || self.shortcuts_open || self.confirmation.is_some() || self.pairing.open || self.procs.open.is_some() || self.title_menu.is_some() {
            return;
        }
        // GPUI draws over the native views only inside one rect: the open menu, else the lit drop
        // zone, else the preview card.
        let rect = if let Some((space, x, y)) = self.space_menu.clone() {
            let items = self.space_menu_items(&space);
            let menu = Rect { x, y, w: sidebar::MENU_W, h: self.menu_height(&space) };
            Some(crate::menu::bounds(&items, self.menu_sub.as_deref(), menu, sidebar::MENU_W, sidebar::MENU_ROW_H, self.win.viewport))
        } else if self.pane_menu.is_some() {
            self.pane_menu_bounds()
        } else if let Some(m) = self.message_menu.as_ref() {
            Some(Rect { x: m.x, y: m.y, w: super::messages::MENU_W, h: Self::message_menu_height() })
        } else if let Some(m) = self.link_menu.as_ref() {
            Some(m.bounds(self.win.viewport))
        } else if let Some(r) = self.footer_menu_rect() {
            Some(r)
        } else if let Some(h) = self.grid_drop_highlight() {
            Some(h)
        } else {
            self.preview_rect()
        };
        self.native.overlay(rect.map(|r| [f64::from(r.x), f64::from(r.y), f64::from(r.w), f64::from(r.h)]));
    }

    /// The sidebar for `/state`.
    pub fn sidebar_json(&self) -> serde_json::Value {
        use serde_json::json;
        let rows: Vec<_> = self.sidebar_rows().into_iter().map(|r| {
            let space = self.spaces.iter().find(|s| s.id == r.id);
            let tab = space.map(crate::directory::Tab::of);
            let status = tab.as_ref().and_then(|t| t.status.as_ref()).filter(|st| self.status_dots.contains(status::rank(st)));
            json!({"id": r.id, "sound": tab.as_ref().is_some_and(|t| t.sounds(&r.host)), "session": r.session, "name": space.map(|s| s.name.clone()), "active": self.space_id.as_deref() == Some(r.id.as_str()),
                "frame": [r.rect.x, r.rect.y, r.rect.w, r.rect.h], "more": [r.more.x, r.more.y, r.more.w, r.more.h],
                "tile": crate::racks::desktop::SIDEBAR_TILE, "stack": tab.as_ref().map_or(0, |t| sidebar::stack(t.tiles.len(), crate::racks::desktop::SIDEBAR_TILE).len()),
                "status": status.map(status::rank), "dot": status.is_some_and(|st| !matches!(st, PaneStatus::Idle)),
                "panes": space.map(|s| leaves_of(&s.root).len()).unwrap_or(0), "pane_over": self.pane_is_over(&r.id)})
        }).collect();
        let r = self.sidebar_rect();
        let placed = self.sidebar_layout();
        let top = sidebar::top(r);
        let rect = |r: Rect| json!([r.x, r.y, r.w, r.h]);
        let foot = sidebar::foot(r, self.win.sidebar_filter.is_some());
        let groups = crate::directory::groups();
        json!({
            "open": self.win.sidebar_open, "shown": self.sidebar_shown(), "frame": [r.x, r.y, r.w, r.h], "rows": rows,
            "top": {"toggle": rect(top.toggle), "agents": rect(top.agents), "palette": rect(top.palette), "new": rect(top.new)},
            "foot": {"filter": rect(foot.filter), "new_session": rect(foot.new_session), "add_host": foot.add_host.map(rect), "settings": foot.settings.map(rect)},
            "filter": self.win.sidebar_filter.as_ref().map(|f| json!({"query": f.query, "typing": f.typing})),
            "collapsed_top": top.collapsed, "more_open": self.sidebar_more, "width": self.win.sidebar_width,
            "scroll": self.win.sidebar_scroll, "content": placed.content, "list": [r.x, sidebar::TOP_H, r.w, sidebar::list_height(r)],
            "hosts": placed.hosts.iter().map(|(key, f)| {
                let [new, fold] = sidebar::heading_buttons(*f);
                json!({"host": key, "frame": rect(*f), "sound": self.host_heading_sounds(&groups, key), "collapsed": self.win.sidebar_collapsed.contains(key), "new": rect(new), "fold": rect(fold)})
            }).collect::<Vec<_>>(),
            "sessions": placed.labels.iter().map(|l| {
                let [new, fold] = sidebar::heading_buttons(l.rect);
                json!({"host": l.host, "session": l.session, "name": self.sidebar_session_name(&l.host, &l.session), "sound": self.session_heading_sounds(&groups, &l.host, &l.session), "frame": rect(l.rect),
                    "collapsed": self.win.sidebar_collapsed.contains(&sidebar::session_fold_key(&l.host, &l.session)), "new": rect(new), "fold": rect(fold)})
            }).collect::<Vec<_>>(),
            "away": placed.away.iter().map(|t| json!({"host": t.host, "session": t.session, "id": t.id, "name": away_tab(&groups, &t.host, &t.id).map(|a| a.name.clone()), "sound": away_tab(&groups, &t.host, &t.id).is_some_and(|a| a.sounds(&t.host)), "frame": rect(t.rect)})).collect::<Vec<_>>(),
            "new_sessions": placed.new_sessions.iter().map(|(host, f)| json!({"host": host, "frame": rect(*f)})).collect::<Vec<_>>(),
            "session_drag": self.session_drag.as_ref().map(|(host, session, at)| json!({"host": host, "session": session, "insertion": at})),
            "drag": self.space_drag.as_ref().map(|d| json!({"space": d.space, "target": d.target.as_ref().map(describe_target), "insertion": self.space_drag_insertion().map(|(_, i)| i), "insertion_session": self.space_drag_insertion().map(|(s, _)| s), "hint": self.space_drag_hint(),
                "screen": d.screen.map(|(x, y)| [x, y]), "measured": self.space_drag_world.as_ref().map(|w| json!({"origin": [w.origin.0, w.origin.1], "windows": w.windows.iter().filter(|d| !d.little).map(|d| d.id.clone()).collect::<Vec<_>>(), "popover": w.popover.as_ref().map(|p| p.cards.len())}))})),
            // A drag from any window, as this window draws it.
            "hovered": space_hover().map(|h| json!({"space": h.space, "source": h.source, "target": h.target.as_ref().map(describe_target), "insertion": self.space_drag_insertion().map(|(_, i)| i), "outlined": self.space_drag_outlined(), "floating": h.floating,
                "chip": h.chip.filter(|(w, _)| *w == self.window_id).map(|(_, (x, y))| [x, y])})),
            "pane_drag": self.pane_drag.as_ref().map(|d| json!({"pane": d.pane, "label": d.label, "away": d.away.as_ref().map(describe_away), "drop": d.drop.as_ref().map(|g| json!({"target": g.target, "zone": g.zone.label()})), "hint": self.pane_drag_hint(), "new_space": self.pane_is_over_new_space(),
                "screen": d.screen.map(|(x, y)| [x, y]), "measured": self.pane_out.world.as_ref().map(|w| w.windows.iter().filter(|d| !d.little).map(|d| d.id.clone()).collect::<Vec<_>>()),
                "hold": self.pane_out.hold.as_ref().map(|(w, s)| json!([w, s])), "switched": PANE_APP.with(|a| a.borrow().switched.clone()).iter().map(|(w, s)| json!([w, s])).collect::<Vec<_>>()})),
            "pane_hover": pane_hover().as_ref().map(describe_away), "pane_new_space": self.pane_is_over_new_space(),
            "renaming": self.rename.as_ref().map(|r| json!({"space": r.space, "pane": r.pane, "draft": r.draft, "error": r.error})),
            "menu": self.space_menu.as_ref().map(|(space, _, _)| json!({"space": space, "items": super::menu::json(&self.space_menu_items(space))})),
            "preview": self.preview.as_ref().map(|space| json!({"space": space, "frame": self.preview_rect().map(|r| [r.x, r.y, r.w, r.h]),
                "panes": self.preview_panes(space).iter().map(|(pane, kind, status, last)| json!({"pane": pane, "kind": kind, "status": status, "last": last})).collect::<Vec<_>>(),
                "procs": self.procs.by_space.get(space).map(|p| p.len()).unwrap_or(0)})),
        })
    }

    // MARK: Drawing

    /// The strip over the sidebar's right edge: a press on it drags the edge, which sets the width.
    pub fn sidebar_resize_strip(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let r = self.sidebar_rect();
        div().id("sidebar-resize").absolute().left(px(r.x + r.w - sidebar::EDGE_GRAB / 2.)).top(px(r.y)).w(px(sidebar::EDGE_GRAB)).h(px(r.h)).cursor_col_resize()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.sidebar_resizing = true;
                this.log_sidebar_edge("pressed");
                this.close_preview();
                cx.notify();
            }))
    }
    /// Also appended to a file: the installed app keeps its log lines only in memory.
    fn log_sidebar_edge(&mut self, what: &str) {
        let line = format!("sidebar edge: {what} at width {}", self.win.sidebar_width);
        if !cfg!(test) && let Some(home) = std::env::var_os("HOME") {
            use std::io::Write;
            let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(std::path::Path::new(&home).join("Library/Logs/wheel/sidebar-edge.log")) {
                let _ = writeln!(file, "{at} {line}");
            }
        }
        self.log(line);
    }
    /// The edge is dragged to window x `x`.
    pub(super) fn move_sidebar_edge(&mut self, x: f32) {
        self.win.sidebar_width = sidebar::width_at(x);
    }
    /// The edge is let go: the width is saved with the window.
    pub(super) fn end_sidebar_edge(&mut self) {
        if std::mem::take(&mut self.sidebar_resizing) {
            self.log_sidebar_edge("released");
            self.publish();
        }
    }
    /// The sidebar: the top row, a group per host holding a divider per session and a row per tab,
    /// New Session, the bottom row, the insertion bar of a space drag, the outline of a pane drag.
    pub fn sidebar_element(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        use crate::racks;
        let r = self.sidebar_rect();
        let placed = self.sidebar_layout();
        let insertion = self.space_drag_insertion();
        let dragged = self.space_drag.as_ref().map(|d| d.space.clone());
        let over_new = self.pane_is_over_new_space();
        let groups = crate::directory::groups();
        let mut bar = div().relative().size_full().bg(rgb(racks::WINDOW_BG))
            .overflow_hidden();
        // A square control at `rect`, its face centred.
        let at = |rect: Rect, id: &'static str, tip: &'static str| div().id(id).tooltip(crate::tooltip::tip(tip)).absolute().left(px(rect.x - r.x)).top(px(rect.y - r.y)).w(px(rect.w)).h(px(rect.h))
            .flex().items_center().justify_center().rounded(px(rect.w / 2.));

        // The top row: the toggle after the traffic lights, then ⌘ and + that left the title row.
        let top = sidebar::top(r);
        bar = bar.child(at(top.toggle, "sidebar-toggle", "Hide the sidebar").cursor_pointer().hover(|s| s.bg(rgb(racks::SURFACE_RAISED)))
            .children(self.symbol("sidebar.left", 14., racks::TEXT_SECONDARY))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.press_title(&header::Hit::Sidebar);
                cx.notify();
            })));
        // A square button that runs `press`.
        let button = |rect: Rect, id: &'static str, tip: &'static str, press: fn(&mut Self), cx: &mut Context<Self>| at(rect, id, tip).cursor_pointer().hover(|s| s.bg(rgb(racks::SURFACE_RAISED)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                press(this);
                cx.notify();
            }));
        // What makes a tab or session on this window's wheeld is inert while that wheeld cannot take it.
        let live = self.link == Link::Up;
        let idle = |rect: Rect, id: &'static str, tip: &'static str| at(rect, id, tip).cursor_default();
        let waiting = wheel_gpui_core::agent_list::waiting(&crate::directory::agents());
        bar = bar.child(button(top.agents, "sidebar-agents", "Agents", |c| c.press_title(&header::Hit::Agents), cx).children(self.symbol(header::AGENTS_ICON, 14., racks::TEXT_SECONDARY))
            .children((waiting > 0).then(|| div().absolute().top(px(-3.)).right(px(-4.)).min_w(px(14.)).h(px(14.)).px(px(3.)).rounded(px(7.)).flex().items_center().justify_center()
                .bg(rgb(racks::NEEDS_YOU)).text_color(rgb(racks::ON_ACCENT)).font_weight(FontWeight::BOLD).text_size(px(9.)).line_height(px(14.)).child(if waiting > 99 { "99+".to_owned() } else { waiting.to_string() }))));
        if top.collapsed {
            bar = bar.child(button(top.more, "sidebar-more", "More", Self::toggle_sidebar_more, cx).children(self.symbol("ellipsis", 14., racks::TEXT_PRIMARY)));
        } else {
            bar = bar.child(button(top.palette, "sidebar-palette", "Command palette", |c| c.press_title(&header::Hit::Palette), cx)
                .child(div().text_size(rems(15. / 16.)).line_height(rems(15. / 16.)).text_color(rgb(racks::TEXT_CODE)).child("⌘")));
            let face = self.symbol("plus", 13., if live { racks::TEXT_PRIMARY } else { racks::TEXT_TERTIARY });
            bar = bar.child(if live { button(top.new, "sidebar-new", "New space", |c| c.press_title(&header::Hit::NewSpace), cx) } else { idle(top.new, "sidebar-new", "New space") }.children(face));
        }

        let foot = sidebar::foot(r, self.win.sidebar_filter.is_some());
        let query = self.sidebar_query().to_owned();
        if self.win.sidebar_filter.is_some() {
            let f = foot.filter;
            bar = bar.child(div().id("sidebar-filter-field").absolute().left(px(f.x - r.x)).top(px(f.y - r.y)).w(px(f.w)).h(px(f.h)).rounded_full().bg(rgb(racks::SURFACE_RAISED))
                .px(px(7.)).flex().items_center().gap(px(5.)).text_size(rems(13. / 16.)).cursor_text()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.open_sidebar_filter();
                    cx.notify();
                }))
                .child(filter_mark())
                .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().child(self.field_element(&super::fields::FieldId::SidebarFilter, &query)))
                .child(div().id("sidebar-filter-clear").flex_none().cursor_pointer().w(px(14.)).h(px(14.)).rounded_full().bg(rgb(racks::TEXT_PRIMARY)).flex().items_center().justify_center()
                    .text_size(px(8.)).font_weight(FontWeight::BOLD).text_color(rgb(racks::SURFACE_RAISED)).child("✕")
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_sidebar_filter();
                        cx.notify();
                    }))));
        } else {
            bar = bar.child(button(foot.filter, "sidebar-filter", "Filter", Self::open_sidebar_filter, cx).children(self.symbol("line.3.horizontal.decrease.circle", 14., racks::TEXT_SECONDARY)));
        }
        let face = self.symbol("plus.rectangle.on.rectangle", 13., if live { racks::TEXT_SECONDARY } else { racks::TEXT_TERTIARY });
        bar = bar.child(if live {
            button(foot.new_session, "sidebar-new-session", "New Session", |c| {
                let host = c.server().to_owned();
                c.sidebar_new_session(&host);
            }, cx)
        } else {
            idle(foot.new_session, "sidebar-new-session", "New Session")
        }.children(face));
        if let Some(rect) = foot.add_host {
            bar = bar.child(button(rect, "sidebar-add-host", "Add Remote Host", Self::begin_add_server, cx).children(self.symbol("globe", 13., racks::TEXT_SECONDARY)));
        }
        if let Some(rect) = foot.settings {
            bar = bar.child(button(rect, "sidebar-settings", "Settings", |c| c.press_title(&header::Hit::Settings), cx).children(self.symbol("gearshape", 13., racks::TEXT_SECONDARY)));
        }

        // The list between the top row and the bottom row scrolls; what is outside it is not built.
        let list_h = sidebar::list_height(r);
        let mut inner = div().absolute().left_0().top(px(-sidebar::TOP_H)).w(px(r.w)).h(px(r.h));
        // A host's heading: its machine glyph and name, and while the pointer is over it New Session
        // and the fold; a folded host keeps its fold showing.
        for (key, rect) in placed.hosts.iter().filter(|(_, rect)| sidebar::in_list(*rect, r)) {
            let group = groups.iter().find(|g| &g.key == key);
            let up = group.is_none_or(|g| g.up);
            let restarting = group.is_some_and(|g| g.restart.blocks());
            let mark = group.and_then(|g| self.host_mark(g));
            let colour = if up { racks::TEXT_SECONDARY } else { racks::TEXT_TERTIARY };
            let name = host_name(&groups, key);
            let folded = self.win.sidebar_collapsed.contains(key);
            let hover = gpui::SharedString::from(format!("sidebar-host-{key}"));
            let [new, fold] = sidebar::heading_buttons(*rect);
            let button = |id: String, at: Rect, tip: &'static str| div().id(gpui::SharedString::from(id)).tooltip(crate::tooltip::tip(tip)).absolute().left(px(at.x - rect.x)).top(px(at.y - rect.y)).w(px(at.w)).h(px(at.h))
                .flex().items_center().justify_center().rounded(px(at.w / 2.)).cursor_pointer().hover(|s| s.bg(rgb(racks::SURFACE_RAISED)));
            let (new_host, fold_host, menu_host) = (key.clone(), key.clone(), key.clone());
            inner = inner.child(div().absolute().left(px(rect.x - r.x)).top(px(rect.y - r.y)).w(px(rect.w)).h(px(rect.h)).group(hover.clone())
                .when(restarting, |d| d.opacity(super::DOWN_OPACITY))
                // A right press offers the host's menu: Restart Server and Remove Host.
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_space_menu(&format!("host:{menu_host}"), f32::from(e.position.x), f32::from(e.position.y));
                    cx.notify();
                }))
                .child(div().size_full().px(px(10.)).pr(px(2. * sidebar::HEAD_BUTTON + 8.)).flex().items_center().gap(px(8.))
                    .child(div().w(px(racks::desktop::SIDEBAR_TILE)).flex_none().flex().justify_center().children(match mark {
                        Some(mark) => Some(self.host_mark_el(key, mark, cx)),
                        None => self.symbol(group.map_or("laptopcomputer", |g| g.icon()), 14., colour),
                    }))
                    .children(self.speaker(self.host_heading_sounds(&groups, key), 13.))
                    .child(div().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(rems(13. / 16.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(colour)).child(lit(&name, &query))))
                .when(up, |d| d.child(button(format!("sidebar-host-new-{key}"), new, "New Session")
                    .invisible().group_hover(hover.clone(), |s| s.visible())
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.sidebar_new_session(&new_host);
                        cx.notify();
                    }))
                    .children(self.symbol("plus.rectangle.on.rectangle", 13., racks::TEXT_SECONDARY))))
                .child(button(format!("sidebar-host-fold-{key}"), fold, if folded { "Show Sessions" } else { "Hide Sessions" })
                    .when(!folded, |d| d.invisible().group_hover(hover.clone(), |s| s.visible()))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.fold_host(&fold_host);
                        cx.notify();
                    }))
                    .children(self.symbol(if folded { "chevron.right" } else { "chevron.down" }, 11., racks::TEXT_SECONDARY))));
        }

        // A session's divider: its name, and while the pointer is over it New Tab and the fold; a
        // folded session keeps its fold showing. A right press offers the session's menu.
        for label in placed.labels.iter().filter(|l| sidebar::in_list(l.rect, r)) {
            let rect = label.rect;
            let key = sidebar::session_fold_key(&label.host, &label.session);
            let folded = self.win.sidebar_collapsed.contains(&key);
            let up = groups.iter().find(|g| g.key == label.host).is_none_or(|g| g.up);
            let hover = gpui::SharedString::from(format!("sidebar-{key}"));
            let [new, fold] = sidebar::heading_buttons(rect);
            let button = |id: String, at: Rect, tip: &'static str| div().id(gpui::SharedString::from(id)).tooltip(crate::tooltip::tip(tip)).absolute().left(px(at.x - rect.x)).top(px(at.y - rect.y)).w(px(at.w)).h(px(at.h))
                .flex().items_center().justify_center().rounded(px(at.w / 2.)).cursor_pointer().hover(|s| s.bg(rgb(racks::SURFACE_RAISED)));
            let (new_at, fold_at) = ((label.host.clone(), label.session.clone()), (label.host.clone(), label.session.clone()));
            let (press_host, press_session) = (label.host.clone(), label.session.clone());
            let lifted = self.session_drag.as_ref().is_some_and(|(h, s, _)| *h == label.host && *s == label.session);
            let restarting = groups.iter().any(|g| g.key == label.host && g.restart.blocks());
            inner = inner.child(div().absolute().left(px(rect.x - r.x)).top(px(rect.y - r.y)).w(px(rect.w)).h(px(rect.h)).group(hover.clone())
                .when(restarting, |d| d.opacity(super::DOWN_OPACITY))
                .when(lifted, |d| d.opacity(0.4))
                .when(up, |d| d.on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, _| {
                    this.session_press_down(&press_host, &press_session, f32::from(e.position.x), f32::from(e.position.y));
                })))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_space_menu(&key, f32::from(e.position.x), f32::from(e.position.y));
                    cx.notify();
                }))
                .child(div().size_full().px(px(10.)).pr(px(2. * sidebar::HEAD_BUTTON + 8.)).flex().items_center().gap(px(6.))
                    .children(self.speaker(self.session_heading_sounds(&groups, &label.host, &label.session), 12.))
                    .child(div().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(rems(11.5 / 16.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_TERTIARY))
                        .child(lit(&self.sidebar_session_name(&label.host, &label.session), &query))))
                .when(up, |d| d.child(button(format!("sidebar-session-new-{}-{}", label.host, label.session), new, "New Tab")
                    .invisible().group_hover(hover.clone(), |s| s.visible())
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.sidebar_new_tab(&new_at.0, &new_at.1);
                        cx.notify();
                    }))
                    .children(self.symbol("plus.circle", 13., racks::TEXT_SECONDARY))))
                .child(button(format!("sidebar-session-fold-{}-{}", label.host, label.session), fold, if folded { "Show Tabs" } else { "Hide Tabs" })
                    .when(!folded, |d| d.invisible().group_hover(hover.clone(), |s| s.visible()))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.fold_session(&fold_at.0, &fold_at.1);
                        cx.notify();
                    }))
                    .children(self.symbol(if folded { "chevron.right" } else { "chevron.down" }, 11., racks::TEXT_SECONDARY))));
        }

        // A row per tab: this window's host's, then every other host's.
        for row in placed.rows.iter().filter(|row| sidebar::in_list(row.rect, r)) {
            let Some(space) = self.spaces.iter().find(|s| s.id == row.id) else { continue };
            let restarting = groups.iter().any(|g| g.key == row.host && g.restart.blocks());
            let tab = crate::directory::Tab::of(space);
            let active = self.space_id.as_deref() == Some(row.id.as_str());
            let (id, rr, more) = (row.id.clone(), row.rect, row.more);
            // A space in a little window dims, and its ••• is the back icon (BackFromLittleButton).
            let away = self.little_showing(&id).is_some();
            let dimmed = dragged.as_deref() == Some(id.as_str());
            let renaming = self.rename.as_ref().filter(|rn| rn.space == id && rn.pane.is_none()).cloned();
            let (press_id, menu_id, more_id) = (id.clone(), id.clone(), id.clone());
            let group = gpui::SharedString::from(format!("sidebar-tab-{id}"));
            let name: gpui::AnyElement = match renaming {
                Some(rn) => div().flex_1().min_w(px(0.)).flex().flex_col().child(
                    div().h(px(20.)).px(px(4.)).rounded_sm().bg(rgb(racks::BG_PANE)).border_1().border_color(rgb(ACCENT)).overflow_hidden().whitespace_nowrap().text_xs().flex().items_center()
                        .child(self.field_element(&super::fields::FieldId::SpaceName, &rn.draft))).into_any_element(),
                None => sidebar_name(&tab.name, &query, if active { racks::TEXT_PRIMARY } else { racks::TEXT_CODE }),
            };
            let el = self.sidebar_tab(&tab, &row.host, rr, r, active, cx)
                .group(group.clone())
                .when(restarting, |d| d.opacity(super::DOWN_OPACITY))
                .when(dimmed, |d| d.opacity(0.4))
                .when(away && !dimmed, |d| d.opacity(super::little::AWAY_OPACITY))
                .when(self.pane_is_over(&id), |d| d.child(drop_outline()))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    if this.rename.as_ref().is_some_and(|rn| rn.space == press_id && rn.pane.is_none()) {
                        cx.stop_propagation();
                        return;
                    }
                    // A control-click asks for the menu, as a right press does.
                    if e.modifiers.control {
                        cx.stop_propagation();
                        this.open_space_menu(&press_id, f32::from(e.position.x), f32::from(e.position.y));
                        cx.notify();
                        return;
                    }
                    this.space_press_down(&press_id, f32::from(e.position.x), f32::from(e.position.y));
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_space_menu(&menu_id, f32::from(e.position.x), f32::from(e.position.y));
                    cx.notify();
                }))
                .child(name)
                .child(div().w(px(more.w)).h(px(more.h)).flex_none().rounded_full().flex().items_center().justify_center().text_size(rems(11. / 16.)).text_color(rgb(racks::TEXT_SECONDARY)).cursor_pointer()
                    .hover(|s| s.bg(rgb(racks::SURFACE_RAISED)))
                    .when(!away, |d| d.invisible().group_hover(group, |s| s.visible()))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        if away {
                            this.press(format!("back space {more_id}"));
                            this.bring_back(&more_id, cx);
                        } else {
                            this.open_space_menu(&more_id, f32::from(e.position.x), f32::from(e.position.y));
                        }
                        cx.notify();
                    }))
                    .child(if away { "↩" } else { "•••" }));
            inner = inner.child(el);
            if let Some(err) = self.rename.as_ref().filter(|rn| rn.space == id && rn.pane.is_none()).and_then(|rn| rn.error.clone()) {
                inner = inner.child(div().absolute().left(px(rr.x - r.x + 6.)).top(px(rr.y - r.y + rr.h)).w(px(rr.w - 12.)).text_xs().text_color(rgb(RED)).child(err));
            }
        }

        // Another host's tabs: a press moves this window to that host and shows the tab.
        for row in placed.away.iter().filter(|row| sidebar::in_list(row.rect, r)) {
            let Some(tab) = away_tab(&groups, &row.host, &row.id) else { continue };
            let up = groups.iter().find(|g| g.key == row.host).is_none_or(|g| g.up);
            let restarting = groups.iter().any(|g| g.key == row.host && g.restart.blocks());
            let mut el = self.sidebar_tab(tab, &row.host, row.rect, r, false, cx).child(sidebar_name(&tab.name, &query, if up { racks::TEXT_CODE } else { racks::TEXT_TERTIARY }))
                .when(restarting, |d| d.opacity(super::DOWN_OPACITY));
            if up {
                let row = row.clone();
                el = el.on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.show_away(&row.host, &row.session, &row.id);
                    cx.notify();
                }));
            } else {
                el = el.cursor_default();
            }
            inner = inner.child(el);
        }

        // New Session under a host with no session.
        for (host, rect) in placed.new_sessions.iter().filter(|(_, rect)| sidebar::in_list(*rect, r)) {
            let (host, rect) = (host.clone(), *rect);
            let up = groups.iter().find(|g| g.key == host).is_none_or(|g| g.up);
            let colour = if up { racks::TEXT_SECONDARY } else { racks::TEXT_TERTIARY };
            let mut el = div().absolute().left(px(rect.x - r.x)).top(px(rect.y - r.y)).w(px(rect.w)).h(px(rect.h)).px(px(10.)).rounded_full().flex().items_center().gap(px(8.))
                .child(div().w(px(racks::desktop::SIDEBAR_TILE)).flex_none().flex().justify_center().children(self.symbol("plus.rectangle.on.rectangle", 14., colour)))
                .child(div().text_size(rems(13. / 16.)).text_color(rgb(colour)).child("New Session"));
            if up {
                el = el.cursor_pointer().hover(|s| s.bg(rgb(racks::TITLEBAR_HOST_PILL)))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.sidebar_new_session(&host);
                        cx.notify();
                    }));
            }
            inner = inner.child(el);
        }

        if let Some(bar_rect) = insertion.and_then(|(session, i)| sidebar::bar_rect(placed.lists.iter().find(|l| l.session == session)?, i)) {
            inner = inner.child(div().absolute().left(px(bar_rect.x - r.x)).top(px(bar_rect.y - r.y)).w(px(bar_rect.w)).h(px(bar_rect.h)).rounded_full().bg(rgb(ACCENT)));
        }
        if let Some(bar_rect) = self.session_drag_bar().and_then(|(host, i)| sidebar::session_bar_rect(&placed, host, i)) {
            inner = inner.child(div().absolute().left(px(bar_rect.x - r.x)).top(px(bar_rect.y - r.y)).w(px(bar_rect.w)).h(px(bar_rect.h)).rounded_full().bg(rgb(ACCENT)));
        }
        bar = bar.child(div().absolute().left_0().top(px(sidebar::TOP_H)).w(px(r.w)).h(px(list_h)).overflow_hidden()
            .on_scroll_wheel(cx.listener(|this, e: &gpui::ScrollWheelEvent, _, cx| {
                cx.stop_propagation();
                this.scroll_sidebar(-f32::from(e.delta.pixel_delta(px(20.)).y));
                this.move_session_drag(f32::from(e.position.x), f32::from(e.position.y));
                cx.notify();
            }))
            .child(inner));

        // The drop outline is an overlay: a border would take layout space and shift the rows.
        bar.when(over_new, |d| d.child(drop_outline()))
    }

    /// What `g`'s heading marks. This Mac stages no version beside its wheeld, so its update is
    /// the one the app carries.
    pub(super) fn host_mark(&self, g: &crate::directory::Group) -> Option<sidebar::HostMark> {
        let update = if g.key == crate::daemon::LOCAL {
            let bundled = super::server::with(|sv| sv.control.service().and_then(|s| s.bundled_source.clone())).flatten();
            // `id` is set by the first `status`; before it the source says nothing.
            crate::server::restart_waiting(g.up, (!g.id.is_empty()).then_some(g.source.as_str()), bundled.as_deref(), 0)
        } else {
            g.update == Some(true)
        };
        // A restart that gave up on a server still down reads as not connected.
        let lost = g.restart.blocks() && g.restart.phase() == crate::restart::Phase::Failed;
        sidebar::HostMark::of(g.key == crate::daemon::LOCAL, g.up && !lost, g.restart.blocks() && !lost, g.failed || lost, g.behind, update)
    }

    /// Stands in the machine icon's place; an update and a lost link can be pressed.
    fn host_mark_el(&self, key: &str, mark: sidebar::HostMark, cx: &mut Context<Self>) -> gpui::AnyElement {
        use sidebar::HostMark::*;
        let glyph = match mark {
            Connecting | Restarting => Some(crate::status::arc(crate::racks::TEXT_SECONDARY).into_any_element()),
            Unreachable => self.symbol("wifi.slash", 13., ORANGE),
            Update => self.symbol("arrow.up.circle", 14., crate::racks::ACCENT),
            MustUpdate | OtherLevel { .. } => self.symbol(BLOCKED_ICON, 14., crate::racks::BLOCKED),
        };
        let el = div().id(gpui::SharedString::from(format!("sidebar-host-mark-{key}"))).tooltip(crate::tooltip::tip(mark.words()))
            .flex_none().size(px(20.)).rounded_full().flex().items_center().justify_center().children(glyph);
        if !matches!(mark, Update | MustUpdate | Unreachable) {
            return el.into_any_element();
        }
        let key = key.to_owned();
        el.cursor_pointer().hover(|s| s.bg(rgb(crate::racks::SURFACE_RAISED)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if matches!(mark, Update | MustUpdate) { this.press_host_update(&key) } else { this.press_host_retry(&key) }
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn press_host_retry(&mut self, host: &str) {
        self.press(format!("sidebar retry {host}"));
        crate::directory::ask(crate::directory::Ask::Redial { window: self.window_id.clone(), server: host.to_owned() });
    }

    pub(super) fn press_host_update(&mut self, host: &str) {
        self.press(format!("sidebar update {host}"));
        if host == crate::daemon::LOCAL {
            // The app's own control, whichever server this window shows.
            let spaces = crate::directory::groups().iter().find(|g| g.key == host).map_or(0, |g| g.tabs.iter().map(|(_, tabs)| tabs.len()).sum());
            super::server::restart(spaces);
        } else {
            crate::directory::ask(crate::directory::Ask::Update { window: self.window_id.clone(), server: host.to_owned() });
        }
    }

    fn sidebar_session_name(&self, host: &str, session: &str) -> String {
        let name = if host == self.server() {
            self.sessions.iter().find(|s| s.id == session).map(|s| s.name.clone())
        } else {
            crate::directory::groups().iter().find(|g| g.key == host).and_then(|g| g.sessions.iter().find(|(id, _)| id == session).map(|(_, name)| name.clone()))
        };
        name.unwrap_or_else(|| session.to_owned())
    }
    /// A press on another host's tab.
    pub fn show_away(&mut self, host: &str, session: &str, space: &str) {
        self.press(format!("tab {host}:{space}"));
        crate::directory::ask(crate::directory::Ask::Show { window: self.window_id.clone(), server: host.to_owned(), session: session.to_owned(), space: space.to_owned() });
    }
    /// The sidebar's New Session on `host`: on another host it moves this window there.
    pub fn sidebar_new_session(&mut self, host: &str) {
        self.press(format!("sidebar new-session {host}"));
        if host == self.server() {
            self.new_session_named(None);
        } else {
            crate::directory::ask(crate::directory::Ask::NewSession { window: self.window_id.clone(), server: host.to_owned() });
        }
    }
    /// A tab row's pill with its mark: the first pane's tile, the tiles of two more peeking above
    /// it, and the status dot of the tab's most urgent pane, then the speaker while a pane sounds
    /// off screen. `host` is the tab's server. The caller adds the name.
    fn sidebar_tab(&self, tab: &crate::directory::Tab, host: &str, rect: Rect, bar: Rect, active: bool, cx: &App) -> gpui::Div {
        use crate::racks;
        let tile = racks::desktop::SIDEBAR_TILE;
        let front = tab.tiles.first().copied().unwrap_or_else(|| header::Tile::Glyph(header::EMPTY));
        let behind = sidebar::stack(tab.tiles.len(), tile);
        let layers = behind.len();
        let mark = div().relative().w(px(tile)).h(px(tile)).flex_none()
            .children(behind.into_iter().enumerate().map(|(i, at)| {
                let pane = layers - i;
                let colour = match tab.tiles.get(pane) {
                    Some(header::Tile::Glyph(g)) => g.bg,
                    _ => racks::SURFACE_RAISED,
                };
                div().absolute().left(px(at.x)).top(px(at.y)).w(px(at.w)).h(px(at.h)).rounded(px(5.)).bg(rgb(colour)).opacity(if pane == 1 { 0.65 } else { 0.4 })
            }))
            .child(div().absolute().left_0().top_0().child(self.pane_tile(front, tile, 6., 8., cx)))
            .children(tab.status.as_ref().and_then(|st| self.tile_mark(st, format!("sidebar-dot-{}", tab.id))).map(|dot| div().absolute().top(px(-4.)).right(px(-4.)).child(dot)));
        div().absolute().left(px(rect.x - bar.x)).top(px(rect.y - bar.y)).w(px(rect.w)).h(px(rect.h)).pl(px(9.)).pr(px(3.)).rounded_full().flex().items_center().gap(px(8.))
            .cursor_pointer()
            .border_1().border_color(rgb(if active { racks::PANE_BORDER_FOCUSED } else { racks::WINDOW_BG }))
            .bg(rgb(if active { racks::TITLEBAR_SESSION_PILL } else { racks::WINDOW_BG }))
            .when(!active, |d| d.hover(|s| s.bg(rgb(racks::TITLEBAR_HOST_PILL))))
            .child(mark)
            .children(self.speaker(tab.sounds(host), 13.).map(|s| s.ml(px(-2.)).mr(px(-3.))))
    }

    /// Whether session `session`'s divider carries the speaker: folded, it hides a tab that would.
    fn session_heading_sounds(&self, groups: &[crate::directory::Group], host: &str, session: &str) -> bool {
        self.sidebar_folds(&sidebar::session_fold_key(host, session)) && Self::session_sounds(groups, host, Some(session))
    }
    /// The same of server `host`'s heading.
    fn host_heading_sounds(&self, groups: &[crate::directory::Group], host: &str) -> bool {
        self.sidebar_folds(host) && Self::session_sounds(groups, host, None)
    }
    /// A filter opens every fold.
    fn sidebar_folds(&self, key: &str) -> bool {
        self.win.sidebar_filter.as_ref().is_none_or(|f| f.query.trim().is_empty()) && self.win.sidebar_collapsed.contains(key)
    }

    /// A status mark on a tile's corner, a tab's or a pane header's: needs-you orange, working
    /// the turning arc, done green, stopped red; idle draws none. A rank the person hid draws none.
    pub(super) fn tile_mark(&self, st: &PaneStatus, id: String) -> Option<gpui::AnyElement> {
        use crate::racks;
        if !self.status_dots.contains(status::rank(st)) {
            return None;
        }
        let colour = match st {
            PaneStatus::Working { .. } => return status::dot(st, &self.status_dots, gpui::ElementId::Name(id.into())),
            PaneStatus::NeedsYou { .. } => racks::NEEDS_YOU,
            PaneStatus::Done => racks::DONE,
            PaneStatus::Stopped { .. } => racks::STOPPED,
            PaneStatus::Idle => return None,
        };
        Some(div().id(gpui::ElementId::Name(id.into())).tooltip(crate::tooltip::tip(&status::label(st))).w(px(9.)).h(px(9.)).rounded_full().bg(rgb(colour)).into_any_element())
    }
    /// The outline round this window while a space drag aims at its body.
    pub fn space_drop_outline(&self) -> Option<gpui::Div> {
        self.space_drag_outlined().then(|| div().absolute().left_0().top_0().size_full().rounded_lg().border_2().border_color(rgb(ACCENT)))
    }
    /// The chip under the pointer during a space or pane drag, naming what is held.
    pub fn drag_chip(&self) -> Option<gpui::Div> {
        let hover = space_hover();
        let (text, at) = if let Some(h) = &hover {
            // A pointer drag's chip is a window of its own; else the window the pointer is in draws it.
            if h.floating {
                return None;
            }
            let (window, at) = h.chip.clone()?;
            if window != self.window_id {
                return None;
            }
            (self.space_name(&h.space).unwrap_or_else(|| h.space.clone()), at)
        } else if let Some(d) = &self.pane_drag {
            // A measured pointer drag's chip is a window of its own.
            if d.by_pointer && d.screen.is_some() {
                return None;
            }
            (if matches!(d.away, Some(PaneAway::NewSpace(_))) { format!("{} → new space", d.label) } else { d.label.clone() }, d.at)
        } else {
            return None;
        };
        Some(div().absolute().left(px(at.0 + 12.)).top(px(at.1 + 12.)).px(px(10.)).py(px(4.)).rounded_md().bg(rgb(crate::racks::SURFACE_CONTROL)).border_1().border_color(rgb(CARD_BORDER)).text_sm().whitespace_nowrap().child(text))
    }
    /// The space's context menu, anchored at the press, with its open submenu.
    pub fn space_menu_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (space, x, y) = self.space_menu.clone()?;
        let items = self.space_menu_items(&space);
        let look = super::menu::Look { w: sidebar::MENU_W, sub_w: sidebar::MENU_W, row_h: sidebar::MENU_ROW_H };
        let drawn = super::menu::Drawn { items: &items, x, y, look, sub: self.menu_sub.as_deref(), owner: &space, prefix: "space-menu" };
        let run = space.clone();
        Some(self.menu_overlay(drawn, Rc::new(move |this, id, cx| this.run_space_menu(id, &run, cx)), Rc::new(|this, sub| this.show_menu_sub(sub)), cx))
    }
    /// The hover preview: the space's grid, each pane with its tile, name and what it asks of the
    /// person (a pane that needs you or stopped is tinted and says why), then one row of chips
    /// for the panes in the tray, cut to what fits with a `+N` chip (SpacePreviewView).
    pub fn preview_card(&self, cx: &App) -> Option<gpui::Div> {
        use crate::racks;
        let space = self.preview.clone()?;
        let r = self.preview_rect()?;
        let info = self.spaces.iter().find(|s| s.id == space)?;
        let inner = r.w - 20.;
        let mut grid = div().relative().w(px(inner)).h(px(sidebar::PREVIEW_GRID_H));
        let (mut leaves, mut dividers) = (vec![], vec![]);
        place(&info.root, Rect { x: 0., y: 0., w: inner, h: sidebar::PREVIEW_GRID_H }, &HashMap::new(), &mut leaves, &mut dividers);
        let count = leaves.len();
        for p in leaves {
            let focused = self.focus.current.as_deref() == Some(p.leaf.id.as_str());
            let (frame, wash) = match &p.leaf.status {
                Some(PaneStatus::NeedsYou { .. }) => (racks::NEEDS_YOU, Some(racks::NEEDS_YOU_ROW_RGBA)),
                Some(PaneStatus::Stopped { .. }) => (racks::STOPPED, Some(racks::STOPPED_ROW_RGBA)),
                _ if focused => (ACCENT, None),
                _ => (CARD_BORDER, None),
            };
            let (line, line_colour) = match &p.leaf.status {
                Some(PaneStatus::NeedsYou { reason, .. }) => (Some(reason.clone().unwrap_or_else(|| "Needs you".into())), Some(racks::NEEDS_YOU)),
                Some(PaneStatus::Stopped { reason }) => (Some(reason.clone().unwrap_or_else(|| "Stopped".into())), Some(racks::STOPPED)),
                _ => (self.last_line(&p.leaf), None),
            };
            let progress = match &p.leaf.status {
                Some(PaneStatus::Working { progress: Some(n), .. }) => Some(*n),
                _ => None,
            };
            let badge = p.leaf.status.as_ref().filter(|st| self.status_dots.contains(status::rank(st))).and_then(|st| match st {
                PaneStatus::NeedsYou { .. } => Some(racks::NEEDS_YOU),
                PaneStatus::Stopped { .. } => Some(racks::STOPPED),
                PaneStatus::Working { .. } => Some(racks::WORKING),
                PaneStatus::Done => Some(racks::DONE),
                PaneStatus::Idle => None,
            });
            // The tile is the pane: as big as the pane lets it, its name under it when there is room,
            // and a reason only for a pane that needs you or stopped.
            let (tile_size, named, reasoned) = sidebar::preview_pane_fit(p.rect.h, line_colour.is_some());
            let tile = div().relative().flex_none().child(self.pane_tile(header::tile(&p.leaf), tile_size, tile_size * 0.3, tile_size * 0.5, cx))
                .children(badge.map(|c| div().absolute().top(px(-4.)).right(px(-4.)).w(px(9.)).h(px(9.)).rounded_full().bg(rgb(c)).border_2().border_color(rgb(racks::SURFACE_CONTROL))));
            let mut pane = div().absolute().left(px(p.rect.x)).top(px(p.rect.y)).w(px(p.rect.w)).h(px(p.rect.h)).p(px(6.)).rounded(px(6.)).bg(rgb(racks::SURFACE_CONTROL)).overflow_hidden()
                .border_1().border_color(rgb(frame)).flex().flex_col().items_center().justify_center().gap(px(4.)).text_center().child(tile);
            if let Some(wash) = wash {
                pane = pane.bg(gpui::rgba(wash));
            }
            if named {
                pane = pane.child(div().max_w_full().flex().items_center().gap(px(4.))
                    .children(self.speaker(crate::sound::any(self.server(), [p.leaf.id.as_str()]), 12.))
                    .child(div().min_w(px(0.)).text_xs().text_color(rgb(DIM)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(preview_name(&p.leaf))));
            }
            if let (true, Some(colour), Some(line)) = (reasoned, line_colour, line) {
                pane = pane.child(div().text_xs().text_color(rgb(colour)).max_h(px(30.)).overflow_hidden().child(line));
            }
            if let Some(n) = progress {
                pane = pane.child(div().w(gpui::relative(0.7)).flex_none().h(px(3.)).rounded_full().bg(rgb(racks::SURFACE_RAISED)).overflow_hidden().child(div().h_full().w(gpui::relative(f32::from(n.min(100)) / 100.)).bg(rgb(racks::WORKING))));
            }
            grid = grid.child(pane);
        }
        let tray: Vec<&Leaf> = info.backgrounded.iter().flat_map(leaves_of).collect();
        let widths: Vec<f32> = tray.iter().map(|l| sidebar::chip_width(&preview_name(l))).collect();
        let shown = sidebar::chips_fit(&widths, inner);
        let mut chips = div().flex().items_center().gap(px(sidebar::CHIP_GAP)).overflow_hidden();
        for l in tray.iter().take(shown) {
            chips = chips.child(div().flex_none().flex().items_center().gap(px(6.)).h(px(sidebar::CHIP_H)).pl(px(3.)).pr(px(9.)).rounded_full().bg(rgb(racks::SURFACE_CONTROL)).border_1().border_color(rgb(CARD_BORDER)).text_xs().text_color(rgb(DIM))
                .child(self.pane_tile(header::tile(l), 15., 4., 8., cx))
                .child(div().max_w(px(sidebar::CHIP_NAME_MAX)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(preview_name(l))));
        }
        if shown < tray.len() {
            chips = chips.child(div().flex_none().flex().items_center().h(px(sidebar::CHIP_H)).px(px(9.)).rounded_full().bg(rgb(racks::SURFACE_CONTROL)).border_1().border_color(rgb(CARD_BORDER)).text_xs().text_color(rgb(DIM)).child(format!("+{}", tray.len() - shown)));
        }
        Some(div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).p(px(10.)).rounded_lg().bg(rgb(CARD_BG)).border_1().border_color(rgb(CARD_BORDER)).flex().flex_col().gap(px(8.))
            .child(div().flex().items_baseline().gap(px(6.))
                .child(div().flex_1().min_w(px(0.)).text_sm().font_weight(FontWeight::SEMIBOLD).whitespace_nowrap().overflow_hidden().text_ellipsis().child(info.name.clone()))
                .child(div().flex_none().text_xs().text_color(rgb(racks::TEXT_TERTIARY)).child(format!("{count} {}", if count == 1 { "pane" } else { "panes" }))))
            .child(grid)
            .children((!tray.is_empty()).then_some(chips)))
    }
}

/// What a pane is called in the preview: the name a person or agent gave it, else the title its
/// program set, else its harness or kind.
fn preview_name(leaf: &Leaf) -> String {
    leaf.name.clone().filter(|n| !n.is_empty()).or_else(|| leaf.title.clone().filter(|t| !t.is_empty()))
        .or_else(|| leaf.harness.clone()).unwrap_or_else(|| leaf.kind.clone())
}

/// The accent outline of a pane drop, laid over its target without taking layout space.
fn drop_outline() -> gpui::Div {
    div().absolute().left_0().top_0().size_full().rounded_md().border_2().border_color(rgb(ACCENT))
}
fn describe_target(target: &SpaceDropTarget) -> String {
    match target {
        SpaceDropTarget::Sidebar { window, session: None, index } => format!("sidebar of {window} at {index}"),
        SpaceDropTarget::Sidebar { window, session: Some(session), index } => format!("sidebar of {window} at {index} of session {session}"),
        SpaceDropTarget::Window(window) => format!("window {window}"),
        SpaceDropTarget::Card { session, index } => format!("card of session {session} at {index}"),
        SpaceDropTarget::Desktop => "the desktop".into(),
        SpaceDropTarget::Nothing => "another host".into(),
    }
}
fn describe_away(away: &PaneAway) -> String {
    match away {
        PaneAway::Beside { pane, dir, space } => format!("{pane} {} in space {space}", crate::grid_drop::Zone::Edge(*dir).label()),
        PaneAway::End(space) => format!("the end of space {space}"),
        PaneAway::NewSpace(window) => format!("a new space in window {window}"),
        PaneAway::Desktop => "the desktop".into(),
    }
}

/// The filter's field while it is open: what it holds, and whether it has the keyboard.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SidebarFilter {
    pub query: String,
    pub typing: bool,
}

pub(super) fn host_name(groups: &[crate::directory::Group], key: &str) -> String {
    groups.iter().find(|g| g.key == key).map_or_else(|| key.to_owned(), |g| g.name.clone())
}

/// The open filter's mark: three shortening bars cut out of a disc (the renderer fills a `.circle.fill` symbol solid).
fn filter_mark() -> gpui::Div {
    let bar = |w: f32| div().w(px(w)).h(px(1.)).bg(rgb(crate::racks::SURFACE_RAISED));
    div().flex_none().w(px(14.)).h(px(14.)).rounded_full().bg(rgb(crate::racks::TEXT_PRIMARY)).flex().flex_col().items_center().justify_center().gap(px(1.5))
        .child(bar(8.)).child(bar(5.)).child(bar(2.))
}

/// `name` with the part the filter matched in the accent colour.
fn lit(name: &str, query: &str) -> gpui::StyledText {
    let found = sidebar::match_range(name, query).map(|range| (range, gpui::HighlightStyle { color: Some(rgb(ACCENT).into()), ..Default::default() }));
    gpui::StyledText::new(name.to_owned()).with_highlights(found)
}

/// A tab row's name, cut with an ellipsis so it never moves the ••• beside it.
fn sidebar_name(name: &str, query: &str, colour: u32) -> gpui::AnyElement {
    div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(rems(13. / 16.)).text_color(rgb(colour)).child(lit(name, query)).into_any_element()
}

fn away_tab<'a>(groups: &'a [crate::directory::Group], host: &str, space: &str) -> Option<&'a crate::directory::Tab> {
    groups.iter().find(|g| g.key == host)?.tabs.iter().flat_map(|(_, tabs)| tabs).find(|t| t.id == space)
}
