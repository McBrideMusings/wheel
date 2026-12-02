//! The spaces sidebar as drawn and driven (SpacesSidebar.swift, SpaceMenu.swift, SpaceDrag.swift,
//! SpacePreview.swift): a row per space of the session shown with its pane stack, its agents'
//! marks, its name and its waiting count, a close button; a press shows the space and a press
//! that moves drags it; a right press opens its menu; a pane's header dragged onto a row moves
//! the pane there; a pointer held over a row opens a preview of its grid.
use super::*;
use super::settings::now_ms;
use crate::sidebar::{self, DropLayer, DropPopover, DropWindow, MenuItem, PaneAway, PaneDrag, PaneTarget, Rename, Row, SpaceDrag, SpaceDropTarget};
use std::path::Path;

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

impl Client {
    /// The sidebar's rectangle: the window's left edge, from the top over the title row's height down to the bottom row.
    pub fn sidebar_rect(&self) -> Rect {
        Rect { x: 0., y: 0., w: sidebar::WIDTH, h: (self.viewport.1 - BOTTOM).max(0.) }
    }
    /// What the sidebar lists: this window's host with the session's spaces and their panes, and
    /// every other connected host with its sessions, in the order the app knows the hosts.
    fn sidebar_sections(&self) -> Vec<sidebar::Section> {
        let here = self.server().to_owned();
        let mine = sidebar::Section {
            host: here.clone(),
            spaces: self.session_spaces().iter().map(|s| (s.id.clone(), s.shown().map(|l| l.id.clone()).collect())).collect(),
            sessions: vec![],
        };
        let groups = crate::directory::groups();
        if !groups.iter().any(|g| g.key == here) {
            return std::iter::once(mine).chain(groups.iter().map(|g| sidebar::Section { host: g.key.clone(), spaces: vec![], sessions: g.sessions.iter().map(|(id, _)| id.clone()).collect() })).collect();
        }
        let mut mine = Some(mine);
        groups.iter().map(|g| if g.key == here { mine.take().unwrap_or_else(|| unreachable!("one group per host")) } else {
            sidebar::Section { host: g.key.clone(), spaces: vec![], sessions: g.sessions.iter().map(|(id, _)| id.clone()).collect() }
        }).collect()
    }
    fn sidebar_layout(&self) -> sidebar::Layout {
        let sections = self.sidebar_sections();
        let r = self.sidebar_rect();
        let content = sidebar::layout(&sections, r, 0.).content;
        sidebar::layout(&sections, r, self.sidebar_scroll.clamp(0., sidebar::max_scroll(content, r)))
    }
    /// Draw the sidebar's symbols into the cache once, with the window's first frame: AppKit draws
    /// each the first time it is asked for, which cost the frame that first showed the sidebar 50 ms.
    pub(super) fn warm_sidebar_symbols(&mut self) {
        if self.sidebar_warm {
            return;
        }
        self.sidebar_warm = true;
        let orchestrator = header::MODES.iter().find(|m| m.0 == "orchestrator").map_or("square.grid.2x2", |m| m.2);
        for (name, size, colour) in [("sidebar.left", 14., crate::racks::TEXT_SECONDARY), ("laptopcomputer", 14., crate::racks::TEXT_SECONDARY), ("laptopcomputer", 14., crate::racks::TEXT_TERTIARY),
            ("server.rack", 14., crate::racks::TEXT_SECONDARY), ("server.rack", 14., crate::racks::TEXT_TERTIARY), ("rectangle.stack", 11., crate::racks::TEXT_SECONDARY),
            ("gearshape", 14., crate::racks::TEXT_SECONDARY), (orchestrator, 14., crate::racks::TEXT_SECONDARY), ("globe", 14., crate::racks::TEXT_SECONDARY),
            ("eye", 13., crate::racks::TEXT_TERTIARY)] {
            drop(self.symbol(name, size, colour));
        }
    }
    /// Scroll the sidebar's list by `dy` points (positive moves the list up), kept inside its range.
    pub fn scroll_sidebar(&mut self, dy: f32) {
        let r = self.sidebar_rect();
        let content = sidebar::layout(&self.sidebar_sections(), r, 0.).content;
        self.sidebar_scroll = (self.sidebar_scroll + dy).clamp(0., sidebar::max_scroll(content, r));
    }
    /// The space rows of the session shown, as drawn.
    pub fn sidebar_rows(&self) -> Vec<Row> {
        self.sidebar_layout().rows
    }
    /// Where a space's row or chip is, for a check that presses it.
    pub fn space_hit_rect(&self, space: &str) -> Option<Rect> {
        self.sidebar_shown().then(|| self.sidebar_rows().into_iter().find(|r| r.id == space).map(|r| r.rect)).flatten()
    }
    /// Whether some agent pane of the session needs the person: the eye's orange dot.
    fn any_needs_you(&self) -> bool {
        self.session_spaces().iter().flat_map(|s| s.shown()).any(|l| matches!(l.status, Some(PaneStatus::NeedsYou { .. })))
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
        let (left, top) = if self.sidebar_shown() { (sidebar::WIDTH + sidebar::GAP, (HEADER - TITLE) / 2.) } else { (inset, HEADER) };
        Rect { x: left, y: top, w: (self.viewport.0 - left - inset).max(0.), h: (self.viewport.1 - top - BOTTOM).max(0.) }
    }
    /// Whether the sidebar draws: the person's choice, except in Orchestrator mode, which has one agent and no spaces to list.
    pub fn sidebar_shown(&self) -> bool {
        self.sidebar_open && self.mode != "orchestrator"
    }
    pub fn set_sidebar(&mut self, open: bool) {
        // Orchestrator mode draws no sidebar, so a toggle there would change nothing the person sees.
        if self.mode == "orchestrator" {
            return;
        }
        if self.sidebar_open != open {
            self.sidebar_open = open;
            self.log(format!("sidebar: {}", if open { "shown" } else { "hidden" }));
            self.cancel_space_drag(false);
            self.cancel_pane_drag();
            self.close_space_menu();
            self.close_preview();
        }
    }
    pub fn toggle_sidebar(&mut self) {
        self.set_sidebar(!self.sidebar_open);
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
        self.select_space(space);
        self.space_press = Some((space.to_owned(), x, y));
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
        }
        if let Some((space, px0, py0)) = self.space_press.clone()
            && self.space_drag.is_none()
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
        let over = if self.sidebar_shown() && self.space_drag.is_none() && self.pane_drag.is_none() && self.space_menu.is_none() && self.rename.is_none() {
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
            w.frame = Rect { x: origin.0, y: origin.1, w: c.viewport.0, h: c.viewport.1 };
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
            return DropWindow { id: self.window_id.clone(), frame: Rect { x: origin.0, y: origin.1, w: f32::MAX, h: f32::MAX }, sidebar: None, rows: vec![], blocks: vec![], list: Rect { x: 0., y: 0., w: 0., h: 0. }, little: true, spaces: vec![], shown: self.space_id.clone(), layers: vec![] };
        }
        let layers = self.layers().into_iter().map(|l| DropLayer { card: l.card.map(|c| at(c.frame)), panes: l.leaves.iter().map(|p| (p.leaf.id.clone(), at(p.rect))).collect() }).collect();
        DropWindow {
            little: false,
            spaces: self.session_ids(),
            shown: self.space_id.clone().filter(|_| !self.space_away()),
            layers,
            id: self.window_id.clone(),
            frame: Rect { x: origin.0, y: origin.1, w: f32::MAX, h: f32::MAX },
            sidebar: self.sidebar_shown().then(|| at(self.sidebar_rect())),
            rows: if self.sidebar_shown() { self.sidebar_rows().into_iter().map(|r| at(r.rect)).collect() } else { vec![] },
            blocks: if self.sidebar_shown() { self.sidebar_rows().iter().map(|r| at(r.block())).collect() } else { vec![] },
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
            SpaceDropTarget::Sidebar { window, index } => self.place_dragged(&space, &window, Some(index), cx),
            SpaceDropTarget::Window(window) => self.place_dragged(&space, &window, None, cx),
            SpaceDropTarget::Card { session, index } => {
                let held = self.sessions.iter().find(|s| s.id == session).map(|s| s.spaces.clone()).unwrap_or_default();
                if let Some(index) = sidebar::drop_move(Some(index), &held, &space) {
                    self.send_layout(|req| ClientMsg::SessionMove { req: Some(req), space, session, index });
                }
            }
            SpaceDropTarget::Desktop => self.drop_on_desktop(&space, drag.screen, cx),
        }
    }
    /// A drop on `window`'s sidebar at `index`, or on its body (the end): the space moves into the
    /// session that window shows, and shows there once wheeld's layout holds it (AppModel.place(_:in:at:)).
    fn place_dragged(&mut self, space: &str, window: &str, index: Option<usize>, cx: &mut App) {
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
        let session = match other {
            Some(handle) => handle.read(cx).ok().and_then(|c| c.session_id.clone()),
            None => self.session_id.clone(),
        };
        let Some(session) = session else {
            self.log(format!("space drag {space}: window {window} shows no session"));
            return;
        };
        let held = self.sessions.iter().find(|s| s.id == session).map(|s| s.spaces.clone()).unwrap_or_default();
        if let Some(index) = sidebar::drop_move(index, &held, space) {
            let space = space.to_owned();
            self.send_layout(|req| ClientMsg::SessionMove { req: Some(req), space, session, index });
        }
        if let Some(handle) = other {
            let space = space.to_owned();
            let _ = handle.update(cx, |c, _, cx| {
                c.pending_show = Some((space, settings::now_ms()));
                c.show_placed();
                cx.notify();
            });
            crate::bring_front(cx, handle);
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
        self.space_drag_world = None;
        if let Some(drag) = self.space_drag.take() {
            self.log(format!("space drag {}: cancelled{}", drag.space, if escape { " by escape" } else { "" }));
        }
        self.publish_space_hover();
    }
    /// The insertion bar's place in this window's sidebar while a drag in any window aims at it:
    /// none beside the dragged row itself.
    pub fn space_drag_insertion(&self) -> Option<usize> {
        let hover = space_hover()?;
        match hover.target? {
            SpaceDropTarget::Sidebar { window, index } if window == self.window_id => sidebar::bar_index(index, &self.session_ids(), &hover.space),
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
            self.select_space(space);
        } else if let Some(handle) = crate::window_handle(window) {
            let _ = handle.update(cx, |c, _, cx| {
                c.select_space(space);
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
        if !self.session_spaces().iter().any(|s| s.id == was) || self.space_id.as_deref() == landed {
            return false;
        }
        self.select_space(was);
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
            self.place_dragged(space, &pending.window, None, cx);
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
        if let Some(named) = leaf.name.as_ref().or(leaf.title.as_ref()) {
            return named.clone();
        }
        let capitalized = |s: &str| { let mut c = s.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() };
        match leaf.kind.as_str() {
            "terminal" => "Terminal".into(),
            "agent" => capitalized(leaf.harness.as_deref().unwrap_or("agent")),
            "web" | "plugin" => leaf.label.clone(),
            "browser" => "Browser".into(),
            "empty" => crate::tray::NEW_PANE.into(),
            _ => leaf.id.clone(),
        }
    }

    // MARK: The menu

    pub fn space_menu_items(&self, space: &str) -> Vec<MenuItem> {
        let home = crate::windows::session_holding(&self.sessions, space);
        let sessions: Vec<(String, String)> = self.sessions.iter().map(|s| (s.id.clone(), s.name.clone())).collect();
        sidebar::menu(space, home.map(|s| s.id.as_str()), &sessions, home.map(|s| s.spaces.as_slice()).unwrap_or(&[]), self.little_showing(space).is_some())
    }
    pub fn open_space_menu(&mut self, space: &str, x: f32, y: f32) {
        if !self.spaces.iter().any(|s| s.id == space) {
            return;
        }
        self.close_preview();
        // The menu stays inside the window: it is moved up when it would run off the bottom.
        let h = self.menu_height(space);
        let y = y.min(self.viewport.1 - h - 4.).max(0.);
        self.pane_menu = None;
        self.message_menu = None;
        self.link_menu = None;
        self.space_menu = Some((space.to_owned(), x, y));
        self.sync_sidebar_overlay();
    }
    /// The menu's height as drawn: its rows, a line per section break, the padding.
    fn menu_height(&self, space: &str) -> f32 {
        let items = self.space_menu_items(space);
        let dividers = items.windows(2).filter(|w| w[0].section != w[1].section).count() as f32;
        items.len() as f32 * sidebar::MENU_ROW_H + dividers * 7. + 8.
    }
    pub fn close_space_menu(&mut self) {
        if self.space_menu.take().is_some() {
            self.sync_sidebar_overlay();
        }
    }
    /// Run a space menu item, as the menu and the debug route do (AppModel.runSpaceMenu).
    pub fn run_space_menu(&mut self, id: &str, space: &str, cx: &mut App) {
        self.close_space_menu();
        let Some(info) = self.spaces.iter().find(|s| s.id == space).cloned() else { return };
        if !self.space_menu_items(space).iter().any(|i| i.id == id && i.enabled) {
            self.log(format!("space menu {space}: {id} not available"));
            return;
        }
        self.log(format!("space menu {space}: {id}"));
        let home = crate::windows::session_holding(&self.sessions, space).cloned();
        let space_id = space.to_owned();
        match id {
            "new-session" => {
                let taken: Vec<&str> = self.sessions.iter().map(|s| s.name.as_str()).collect();
                let name = header::session_name(&taken);
                let req = self.req();
                self.layout_reqs.insert(req);
                self.space_for_new_session = Some((req, space_id));
                self.send(&ClientMsg::SessionNew { req: Some(req), name });
            }
            "left" | "right" => {
                let Some(home) = home else { return };
                let Some(i) = home.spaces.iter().position(|s| s == space) else { return };
                let index = if id == "left" { i - 1 } else { i + 1 };
                self.send_layout(|req| ClientMsg::SessionMove { req: Some(req), space: space_id, session: home.id, index: Some(index) });
            }
            "little" => {
                self.open_little(space, cx);
            }
            "rename" => self.begin_rename(space),
            "copy-path" => cx.write_to_clipboard(ClipboardItem::new_string(info.cwd.clone())),
            "reveal" => cx.reveal_path(Path::new(&info.cwd)),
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
        let others: Vec<String> = self.session_ids().into_iter().filter(|id| id != space).collect();
        if others.is_empty() {
            return;
        }
        let names: Vec<String> = others.iter().filter_map(|id| self.space_name(id)).map(|n| format!("“{n}”")).collect();
        let count = if others.len() == 1 { "1 other space".to_owned() } else { format!("{} other spaces", others.len()) };
        let button = if others.len() == 1 { "Close Other Space" } else { "Close Other Spaces" };
        self.confirm(&format!("Close {count} in this window?"), format!("Every terminal and agent in {} stops.", names.join(", ")), button.into(), Pending::CloseSpaces(others));
    }

    // MARK: Renaming

    pub fn begin_rename(&mut self, space: &str) {
        let Some(name) = self.space_name(space) else { return };
        self.close_space_menu();
        // One name field at a time: the window's or a session's goes.
        self.cancel_name_edit();
        self.rename = Some(Rename { space: space.to_owned(), pane: None, draft: name, error: None, req: None });
    }
    /// Edit `pane`'s name in its header, starting from the name it shows.
    pub fn begin_pane_rename(&mut self, pane: &str) {
        let Some(space) = self.space_holding(pane).map(|s| s.id.clone()) else { return };
        let Some(leaf) = self.leaf(pane) else { return };
        self.close_pane_menu();
        self.cancel_name_edit();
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
                self.log(format!("rename pane {pane} to {name:?}"));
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
                self.log(format!("rename space {space} to {name}"));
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
        // A previewed space that closed or left the session takes its card and its hole with it.
        if self.preview.as_ref().is_some_and(|p| !self.session_ids().contains(p)) {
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
        if let Some(space) = self.preview.clone()
            && now >= self.preview_asked + 2000
        {
            self.preview_asked = now;
            self.request_procs(&space);
            self.redraw_in(2000, cx);
        }
    }
    pub fn open_preview(&mut self, space: &str) {
        if !self.spaces.iter().any(|s| s.id == space) {
            return;
        }
        self.preview = Some(space.to_owned());
        self.preview_asked = now_ms();
        self.request_procs(space);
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
        let procs = self.procs.by_space.get(space).map(Vec::len).unwrap_or(0);
        let lines = procs.clamp(1, 4) + usize::from(procs > 4);
        let h = 28. + sidebar::PREVIEW_GRID_H + 20. + lines as f32 * 18. + 30.;
        let y = row.rect.y.min(self.viewport.1 - BOTTOM - h).max(HEADER);
        Some(Rect { x: sidebar::WIDTH + sidebar::GAP, y, w: sidebar::PREVIEW_W, h })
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
        if self.command_palette.is_some() || self.shortcuts_open || self.settings_open || self.confirmation.is_some() || self.pairing.open || self.procs.open.is_some() || self.queue.open || self.topic.open {
            return;
        }
        // GPUI draws over the native views only inside one rect: the open menu, else the lit drop
        // zone, else the preview card.
        let rect = if let Some((space, x, y)) = self.space_menu.clone() {
            Some(Rect { x, y, w: sidebar::MENU_W, h: self.menu_height(&space) })
        } else if let Some((pane, x, y, level)) = self.pane_menu.clone() {
            Some(Rect { x, y, w: super::panes::MENU_W, h: self.pane_menu_height(&pane, level) })
        } else if let Some(m) = self.message_menu.as_ref() {
            Some(Rect { x: m.x, y: m.y, w: super::messages::MENU_W, h: Self::message_menu_height() })
        } else if let Some(m) = self.link_menu.as_ref() {
            Some(m.bounds(self.viewport))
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
            json!({"id": r.id, "name": space.map(|s| s.name.clone()), "active": self.space_id.as_deref() == Some(r.id.as_str()),
                "frame": [r.rect.x, r.rect.y, r.rect.w, r.rect.h], "close": [r.close.x, r.close.y, r.close.w, r.close.h],
                "pane_rows": r.panes.iter().map(|(pane, rect)| {
                    let leaf = self.leaf(pane);
                    let status = leaf.as_ref().and_then(|l| l.status.as_ref()).filter(|st| self.status_dots.contains(status::rank(st)));
                    json!({"pane": pane, "frame": [rect.x, rect.y, rect.w, rect.h], "tile": crate::racks::desktop::SIDEBAR_TILE, "label": leaf.as_ref().map(|l| self.pane_label(l)),
                        "selected": active_pane(self, &r.id, pane), "status": status.map(status::rank), "dot": status.is_some_and(|st| !matches!(st, PaneStatus::Idle))})
                }).collect::<Vec<_>>(),
                "panes": space.map(|s| leaves_of(&s.root).len()).unwrap_or(0), "pane_over": self.pane_is_over(&r.id)})
        }).collect();
        let r = self.sidebar_rect();
        let placed = self.sidebar_layout();
        let top = sidebar::top(r);
        let rect = |r: Rect| json!([r.x, r.y, r.w, r.h]);
        json!({
            "open": self.sidebar_open, "shown": self.sidebar_shown(), "frame": [r.x, r.y, r.w, r.h], "rows": rows,
            "top": {"toggle": rect(top.toggle), "eye": rect(top.eye), "palette": rect(top.palette), "new": rect(top.new)},
            "footer": sidebar::footer(r).iter().zip(["settings", "orchestrator", "add-host"]).map(|(f, name)| json!({"id": name, "frame": rect(*f)})).collect::<Vec<_>>(),
            "scroll": self.sidebar_scroll, "content": placed.content, "list": [r.x, sidebar::TOP_H, r.w, sidebar::list_height(r)],
            "hosts": placed.hosts.iter().map(|(key, f)| json!({"host": key, "frame": rect(*f)})).collect::<Vec<_>>(),
            "host_sessions": placed.sessions.iter().map(|(host, session, f)| json!({"host": host, "session": session, "frame": rect(*f)})).collect::<Vec<_>>(),
            "drag": self.space_drag.as_ref().map(|d| json!({"space": d.space, "target": d.target.as_ref().map(describe_target), "insertion": self.space_drag_insertion(), "hint": self.space_drag_hint(),
                "screen": d.screen.map(|(x, y)| [x, y]), "measured": self.space_drag_world.as_ref().map(|w| json!({"origin": [w.origin.0, w.origin.1], "windows": w.windows.iter().filter(|d| !d.little).map(|d| d.id.clone()).collect::<Vec<_>>(), "popover": w.popover.as_ref().map(|p| p.cards.len())}))})),
            // A drag from any window, as this window draws it.
            "hovered": space_hover().map(|h| json!({"space": h.space, "source": h.source, "target": h.target.as_ref().map(describe_target), "insertion": self.space_drag_insertion(), "outlined": self.space_drag_outlined(), "floating": h.floating,
                "chip": h.chip.filter(|(w, _)| *w == self.window_id).map(|(_, (x, y))| [x, y])})),
            "pane_drag": self.pane_drag.as_ref().map(|d| json!({"pane": d.pane, "label": d.label, "away": d.away.as_ref().map(describe_away), "drop": d.drop.as_ref().map(|g| json!({"target": g.target, "zone": g.zone.label()})), "hint": self.pane_drag_hint(), "new_space": self.pane_is_over_new_space(),
                "screen": d.screen.map(|(x, y)| [x, y]), "measured": self.pane_out.world.as_ref().map(|w| w.windows.iter().filter(|d| !d.little).map(|d| d.id.clone()).collect::<Vec<_>>()),
                "hold": self.pane_out.hold.as_ref().map(|(w, s)| json!([w, s])), "switched": PANE_APP.with(|a| a.borrow().switched.clone()).iter().map(|(w, s)| json!([w, s])).collect::<Vec<_>>()})),
            "pane_hover": pane_hover().as_ref().map(describe_away), "pane_new_space": self.pane_is_over_new_space(),
            "renaming": self.rename.as_ref().map(|r| json!({"space": r.space, "pane": r.pane, "draft": r.draft, "error": r.error})),
            "menu": self.space_menu.as_ref().map(|(space, _, _)| json!({"space": space, "items": self.space_menu_items(space).iter().map(|i| json!({"id": i.id, "title": i.title, "enabled": i.enabled, "section": i.section, "destructive": i.destructive})).collect::<Vec<_>>()})),
            "preview": self.preview.as_ref().map(|space| json!({"space": space, "frame": self.preview_rect().map(|r| [r.x, r.y, r.w, r.h]),
                "panes": self.preview_panes(space).iter().map(|(pane, kind, status, last)| json!({"pane": pane, "kind": kind, "status": status, "last": last})).collect::<Vec<_>>(),
                "procs": self.procs.by_space.get(space).map(|p| p.len()).unwrap_or(0)})),
        })
    }

    // MARK: Drawing

    /// The sidebar (D2): the top row, a group per host holding its spaces' labels and session rows,
    /// the bottom row, the insertion bar of a space drag, the outline of a pane drag.
    pub fn sidebar_element(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        use crate::racks;
        let r = self.sidebar_rect();
        let placed = self.sidebar_layout();
        let insertion = self.space_drag_insertion();
        let dragged = self.space_drag.as_ref().map(|d| d.space.clone());
        let over_new = self.pane_is_over_new_space();
        let groups = crate::directory::groups();
        let mut bar = div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h)).bg(rgb(racks::WINDOW_BG))
            .border_r_1().border_color(rgb(racks::LINE_SEPARATOR)).overflow_hidden()
            .when(over_new, |d| d.border_2().border_color(rgb(ACCENT)));
        // A square control at `rect`, its face centred.
        let at = |rect: Rect, id: &'static str, tip: &'static str| div().id(id).tooltip(crate::tooltip::tip(tip)).absolute().left(px(rect.x - r.x)).top(px(rect.y - r.y)).w(px(rect.w)).h(px(rect.h))
            .flex().items_center().justify_center().rounded(px(rect.w / 2.));

        // The top row: the toggle after the traffic lights, then the eye, ⌘ and + that left the title row.
        let top = sidebar::top(r);
        let agents = self.mode == "agents";
        let eye_offered = self.mode_offered("agents") || agents;
        let needs_you = self.any_needs_you();
        bar = bar.child(at(top.toggle, "sidebar-toggle", "Hide the sidebar").cursor_pointer().hover(|s| s.bg(rgb(racks::SURFACE_RAISED)))
            .children(self.symbol("sidebar.left", 14., racks::TEXT_SECONDARY))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.press_title(&header::Hit::Sidebar);
                cx.notify();
            })));
        let mut eye = at(top.eye, "sidebar-eye", if agents { "Back to the spaces" } else { "Agents" }).relative().when(agents, |d| d.bg(rgb(ACCENT)))
            .children(self.symbol("eye", 13., if eye_offered { racks::TEXT_PRIMARY } else { racks::TEXT_TERTIARY }))
            .when(needs_you, |d| d.child(div().absolute().top(px(3.)).right(px(3.)).w(px(8.)).h(px(8.)).rounded_full().bg(rgb(racks::NEEDS_YOU))));
        if eye_offered {
            eye = eye.cursor_pointer().when(!agents, |d| d.hover(|s| s.bg(rgb(racks::SURFACE_RAISED))))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.press_title(&header::Hit::Eye);
                    cx.notify();
                }));
        }
        bar = bar.child(eye);
        bar = bar.child(at(top.palette, "sidebar-palette", "Command palette").cursor_pointer().hover(|s| s.bg(rgb(racks::SURFACE_RAISED)))
            .child(div().text_size(px(15.)).line_height(px(15.)).text_color(rgb(racks::TEXT_CODE)).child("⌘"))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.press_title(&header::Hit::Palette);
                cx.notify();
            })));
        bar = bar.child(at(top.new, "sidebar-new", "New space").cursor_pointer().hover(|s| s.bg(rgb(racks::SURFACE_RAISED)))
            .children(self.symbol("plus", 13., racks::TEXT_PRIMARY))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.press_title(&header::Hit::NewSpace);
                cx.notify();
            })));

        // The list between the top row and the bottom row scrolls; what is outside it is not built.
        let list_h = sidebar::list_height(r);
        let mut inner = div().absolute().left_0().top(px(-sidebar::TOP_H)).w(px(r.w)).h(px(r.h));
        // A host's heading: its machine glyph and name.
        for (key, rect) in placed.hosts.iter().filter(|(_, rect)| sidebar::in_list(*rect, r)) {
            let group = groups.iter().find(|g| &g.key == key);
            let up = group.is_none_or(|g| g.up);
            let colour = if up { racks::TEXT_PRIMARY } else { racks::TEXT_TERTIARY };
            let name = group.map_or_else(|| key.clone(), |g| g.name.clone());
            inner = inner.child(div().absolute().left(px(rect.x - r.x)).top(px(rect.y - r.y)).w(px(rect.w)).h(px(rect.h)).px(px(8.)).flex().items_center().gap(px(8.))
                .children(self.symbol(group.map_or("laptopcomputer", |g| g.icon()), 14., if up { racks::TEXT_SECONDARY } else { racks::TEXT_TERTIARY }))
                .child(div().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(rgb(colour)).child(name)));
        }

        // Each space: a label, then a row per pane.
        for row in &placed.rows {
            let label_in = sidebar::in_list(row.rect, r);
            let Some(space) = self.spaces.iter().find(|s| s.id == row.id) else { continue };
            let panes_in: Vec<&(String, Rect)> = row.panes.iter().filter(|(_, p)| sidebar::in_list(*p, r)).collect();
            if !label_in && panes_in.is_empty() {
                continue;
            }
            let active = self.space_id.as_deref() == Some(row.id.as_str());
            let (id, rr, close) = (row.id.clone(), row.rect, row.close);
            // A space in a little window dims, and its close button is the back icon (BackFromLittleButton).
            let away = self.little_showing(&id).is_some();
            let dimmed = dragged.as_deref() == Some(id.as_str());
            let renaming = self.rename.as_ref().filter(|rn| rn.space == id && rn.pane.is_none()).cloned();
            let (press_id, menu_id, close_id) = (id.clone(), id.clone(), id.clone());
            let group = gpui::SharedString::from(format!("space-label-{id}"));
            let mut el = div().group(group.clone()).absolute().left(px(rr.x - r.x)).top(px(rr.y - r.y)).w(px(rr.w)).h(px(rr.h)).px(px(8.)).rounded_md().flex().items_center().gap(px(4.))
                .cursor_pointer()
                .when(dimmed, |d| d.opacity(0.4))
                .when(away && !dimmed, |d| d.opacity(super::little::AWAY_OPACITY))
                .when(self.pane_is_over(&id), |d| d.border_2().border_color(rgb(ACCENT)))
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
                }));
            match renaming {
                Some(rn) => {
                    el = el.child(div().flex_1().min_w(px(0.)).flex().flex_col().child(
                        div().h(px(20.)).px(px(4.)).rounded_sm().bg(rgb(racks::BG_PANE)).border_1().border_color(rgb(ACCENT)).overflow_hidden().whitespace_nowrap().text_xs().flex().items_center()
                            .child(self.field_element(&super::fields::FieldId::SpaceName, &rn.draft))));
                }
                None => {
                    el = el.child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.5))
                        .text_color(rgb(if active { racks::TEXT_CODE } else { racks::TEXT_SECONDARY })).child(space.name.clone()));
                }
            }
            el = el.child(div().w(px(close.w)).h(px(close.h)).flex_none().rounded_sm().flex().items_center().justify_center().text_xs().text_color(rgb(racks::TEXT_SECONDARY)).cursor_pointer()
                .when(!away, |d| d.invisible().group_hover(group.clone(), |s| s.visible()))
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
                .child(if away { "↩" } else { "×" }));
            inner = inner.child(el);
            if let Some(err) = self.rename.as_ref().filter(|rn| rn.space == id && rn.pane.is_none()).and_then(|rn| rn.error.clone()) {
                inner = inner.child(div().absolute().left(px(rr.x - r.x + 6.)).top(px(rr.y - r.y + rr.h)).w(px(rr.w - 12.)).text_xs().text_color(rgb(RED)).child(err));
            }
            for (pane, rect) in panes_in {
                if let Some(el) = self.sidebar_pane_row(&row.id, pane, *rect, r, cx) {
                    inner = inner.child(el);
                }
            }
        }

        // Another host's sessions: a press shows the session in this window, as the session menu does.
        for (host, session, rect) in placed.sessions.iter().filter(|(_, _, rect)| sidebar::in_list(*rect, r)) {
            let group = groups.iter().find(|g| &g.key == host);
            let up = group.is_none_or(|g| g.up);
            let name = group.and_then(|g| g.sessions.iter().find(|(id, _)| id == session)).map_or_else(|| session.clone(), |(_, name)| name.clone());
            let (host, session) = (host.clone(), session.clone());
            let mut el = div().absolute().left(px(rect.x - r.x)).top(px(rect.y - r.y)).w(px(rect.w)).h(px(rect.h)).px(px(8.)).rounded(px(10.)).flex().items_center().gap(px(10.))
                .hover(|s| s.bg(rgb(racks::TITLEBAR_HOST_PILL)))
                .child(div().w(px(racks::desktop::SIDEBAR_TILE)).h(px(racks::desktop::SIDEBAR_TILE)).flex_none().rounded(px(6.)).bg(rgb(racks::SURFACE_RAISED)).flex().items_center().justify_center()
                    .children(self.symbol("rectangle.stack", 11., racks::TEXT_SECONDARY)))
                .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(13.)).text_color(rgb(if up { racks::TEXT_CODE } else { racks::TEXT_TERTIARY })).child(name));
            if up {
                el = el.cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.press(format!("session {host}:{session}"));
                    crate::directory::ask(crate::directory::Ask::Switch { window: this.window_id.clone(), server: host.clone(), session: session.clone() });
                    cx.notify();
                }));
            }
            inner = inner.child(el);
        }

        if let Some(bar_rect) = insertion.and_then(|i| sidebar::bar_rect(&placed.rows, i)) {
            inner = inner.child(div().absolute().left(px(bar_rect.x - r.x)).top(px(bar_rect.y - r.y)).w(px(bar_rect.w)).h(px(bar_rect.h)).rounded_full().bg(rgb(ACCENT)));
        }
        bar = bar.child(div().absolute().left_0().top(px(sidebar::TOP_H)).w(px(r.w)).h(px(list_h)).overflow_hidden()
            .on_scroll_wheel(cx.listener(|this, e: &gpui::ScrollWheelEvent, _, cx| {
                cx.stop_propagation();
                this.scroll_sidebar(-f32::from(e.delta.pixel_delta(px(20.)).y));
                cx.notify();
            }))
            .child(inner));

        // The bottom row: settings, the orchestrator, add host.
        let [settings, orchestrator, add_host] = sidebar::footer(r);
        let orchestrator_icon = header::MODES.iter().find(|m| m.0 == "orchestrator").map_or("square.grid.2x2", |m| m.2);
        bar = bar.child(at(settings, "sidebar-settings", "Settings").cursor_pointer().hover(|s| s.bg(rgb(racks::SURFACE_RAISED)))
            .children(self.symbol("gearshape", 14., racks::TEXT_SECONDARY))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.press_title(&header::Hit::Settings);
                cx.notify();
            })));
        bar = bar.child(at(orchestrator, "sidebar-orchestrator", "Orchestrator").cursor_pointer().hover(|s| s.bg(rgb(racks::SURFACE_RAISED)))
            .children(self.symbol(orchestrator_icon, 14., racks::TEXT_SECONDARY))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.press("sidebar orchestrator".into());
                this.set_mode("orchestrator");
                cx.notify();
            })));
        bar = bar.child(at(add_host, "sidebar-add-host", "Add a host").cursor_pointer().hover(|s| s.bg(rgb(racks::SURFACE_RAISED)))
            .children(self.symbol("globe", 14., racks::TEXT_SECONDARY))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.press("sidebar add-host".into());
                this.begin_add_server();
                cx.notify();
            })));

        bar
    }

    /// One pane of a space as a session row: its 20 pt tile with the status dot, its name, and on
    /// the selected row the ••• that opens the pane's menu. A press shows the space and focuses
    /// the pane, and a press that moves drags it, as a pane header does.
    fn sidebar_pane_row(&self, space: &str, pane: &str, rect: Rect, bar: Rect, cx: &mut Context<Self>) -> Option<gpui::Div> {
        use crate::racks;
        let leaf = self.leaf(pane)?;
        let label = self.pane_label(&leaf);
        let selected = active_pane(self, space, pane);
        let group = gpui::SharedString::from(format!("pane-row-{pane}"));
        let tile = racks::desktop::SIDEBAR_TILE;
        let mark = div().relative().w(px(tile)).h(px(tile)).flex_none()
            .child(div().w(px(tile)).h(px(tile)).rounded(px(6.)).bg(rgb(racks::SURFACE_RAISED)).flex().items_center().justify_center()
                .text_size(px(8.)).font_weight(FontWeight::BOLD).text_color(rgb(racks::TEXT_CODE)).child(header::tile_mark(&leaf.kind, leaf.harness.as_deref())))
            .children(leaf.status.as_ref().and_then(|st| self.sidebar_dot(st, pane)).map(|dot| div().absolute().top(px(-4.)).right(px(-4.)).child(dot)));
        let (press_space, press_pane, press_label, menu_pane, dots_pane) = (space.to_owned(), pane.to_owned(), label.clone(), pane.to_owned(), pane.to_owned());
        let origin = (rect.x, rect.y);
        let el = div().group(group.clone()).absolute().left(px(rect.x - bar.x)).top(px(rect.y - bar.y)).w(px(rect.w)).h(px(rect.h)).px(px(8.)).rounded(px(10.)).flex().items_center().gap(px(10.))
            .cursor_pointer()
            .bg(rgb(if selected { racks::TITLEBAR_SESSION_PILL } else { racks::WINDOW_BG }))
            .when(!selected, |d| d.hover(|s| s.bg(rgb(racks::TITLEBAR_HOST_PILL))))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
                this.press(format!("pane row {press_pane}"));
                this.close_space_menu();
                this.select_space(&press_space);
                this.focus_pane(&press_pane);
                this.pane_press_down(&press_pane, &press_label, x, y, (x - origin.0, y - origin.1));
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.focus_pane(&menu_pane);
                this.open_pane_menu(&menu_pane, f32::from(e.position.x), f32::from(e.position.y), 0);
                cx.notify();
            }))
            .child(mark)
            .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(13.))
                .text_color(rgb(if selected { racks::TEXT_PRIMARY } else { racks::TEXT_CODE })).child(label))
            .child(div().w(px(24.)).h(px(24.)).flex_none().rounded_full().flex().items_center().justify_center().text_size(px(11.)).text_color(rgb(racks::TEXT_SECONDARY))
                .when(!selected, |d| d.invisible().group_hover(group, |s| s.visible()))
                .cursor_pointer().hover(|s| s.bg(rgb(racks::SURFACE_RAISED)))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.focus_pane(&dots_pane);
                    this.open_pane_menu(&dots_pane, f32::from(e.position.x), f32::from(e.position.y), 0);
                    cx.notify();
                }))
                .child("•••"));
        Some(el)
    }

    /// A pane's status mark in a session row: needs-you orange, working the turning arc, done
    /// green, stopped red; idle draws none. A rank the person hid draws none.
    fn sidebar_dot(&self, st: &PaneStatus, pane: &str) -> Option<gpui::AnyElement> {
        use crate::racks;
        if !self.status_dots.contains(status::rank(st)) {
            return None;
        }
        let ring = |colour: u32| div().w(px(9.)).h(px(9.)).rounded_full().bg(rgb(colour));
        match st {
            PaneStatus::Working { .. } => status::dot(st, &self.status_dots, gpui::ElementId::Name(format!("sidebar-dot-{pane}").into())),
            PaneStatus::NeedsYou { .. } => Some(ring(racks::NEEDS_YOU).into_any_element()),
            PaneStatus::Done => Some(ring(racks::DONE).into_any_element()),
            PaneStatus::Stopped { .. } => Some(ring(racks::STOPPED).into_any_element()),
            PaneStatus::Idle => None,
        }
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
    /// The space's context menu, anchored at the press.
    pub fn space_menu_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (space, x, y) = self.space_menu.clone()?;
        let items = self.space_menu_items(&space);
        let mut list = div().absolute().left(px(x)).top(px(y)).w(px(sidebar::MENU_W)).py(px(4.)).rounded_md().bg(rgb(crate::racks::SURFACE_CONTROL)).border_1().border_color(rgb(CARD_BORDER)).flex().flex_col().text_sm();
        let mut last_section = None;
        for item in items {
            if last_section.is_some_and(|s| s != item.section) {
                list = list.child(div().h(px(1.)).my(px(3.)).bg(rgb(CARD_BORDER)));
            }
            last_section = Some(item.section);
            let (id, sp) = (item.id.clone(), space.clone());
            let colour = if !item.enabled { crate::racks::TEXT_TERTIARY } else if item.destructive { RED } else { crate::racks::TEXT_PRIMARY };
            let mut row = div().h(px(sidebar::MENU_ROW_H)).px(px(10.)).flex().items_center().text_color(rgb(colour)).child(item.title.clone());
            if item.enabled {
                row = row.cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.run_space_menu(&id, &sp, cx);
                    cx.notify();
                }));
            }
            list = list.child(row);
        }
        Some(list)
    }
    /// The hover preview: the space's grid as the panes look, each with its kind, its mark and
    /// its last line, then the processes its panes started (SpacePreviewView).
    pub fn preview_card(&self) -> Option<gpui::Div> {
        let space = self.preview.clone()?;
        let r = self.preview_rect()?;
        let info = self.spaces.iter().find(|s| s.id == space)?;
        let mut grid = div().relative().w(px(r.w - 20.)).h(px(sidebar::PREVIEW_GRID_H));
        let (mut leaves, mut dividers) = (vec![], vec![]);
        place(&info.root, Rect { x: 0., y: 0., w: r.w - 20., h: sidebar::PREVIEW_GRID_H }, &HashMap::new(), &mut leaves, &mut dividers);
        for p in leaves {
            let title = match p.leaf.kind.as_str() {
                "agent" => p.leaf.harness.clone().unwrap_or_else(|| "agent".into()),
                "terminal" => "terminal".into(),
                other => other.to_owned(),
            };
            let focused = self.focus.current.as_deref() == Some(p.leaf.id.as_str());
            let mut pane = div().absolute().left(px(p.rect.x)).top(px(p.rect.y)).w(px(p.rect.w)).h(px(p.rect.h)).p(px(6.)).rounded_sm().bg(rgb(crate::racks::SURFACE_CONTROL)).overflow_hidden()
                .border_1().border_color(rgb(if focused { ACCENT } else { CARD_BORDER })).flex().flex_col().gap(px(4.))
                .child(div().flex().items_center().gap(px(5.)).text_xs().font_weight(FontWeight::SEMIBOLD).child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().child(title))
                    .child(div().w(px(12.)).h(px(12.)).flex_none().children(p.leaf.status.as_ref().and_then(|s| status::dot(s, &self.status_dots, gpui::ElementId::Name(format!("preview-dot-{}", p.leaf.id).into()))))));
            if let Some(last) = self.last_line(&p.leaf) {
                pane = pane.child(div().text_xs().text_color(rgb(DIM)).overflow_hidden().child(last));
            }
            grid = grid.child(pane);
        }
        let procs = self.procs.by_space.get(&space).cloned().unwrap_or_default();
        let mut list = div().flex().flex_col().gap(px(2.)).text_xs();
        if procs.is_empty() {
            list = list.child(div().text_color(rgb(DIM)).child("No processes running"));
        } else {
            for p in procs.iter().take(4) {
                list = list.child(div().flex().gap(px(6.)).child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().child(p.name.clone())).child(div().text_color(rgb(DIM)).child(format!("{:.0}%", p.cpu))));
            }
            if procs.len() > 4 {
                list = list.child(div().text_color(rgb(DIM)).child(format!("+{} more", procs.len() - 4)));
            }
        }
        Some(div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).p(px(10.)).rounded_lg().bg(rgb(CARD_BG)).border_1().border_color(rgb(CARD_BORDER)).flex().flex_col().gap(px(8.))
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).whitespace_nowrap().overflow_hidden().child(info.name.clone()))
            .child(grid)
            .child(div().text_xs().text_color(rgb(DIM)).whitespace_nowrap().overflow_hidden().child(info.cwd.clone()))
            .child(list))
    }
}

fn describe_target(target: &SpaceDropTarget) -> String {
    match target {
        SpaceDropTarget::Sidebar { window, index } => format!("sidebar of {window} at {index}"),
        SpaceDropTarget::Window(window) => format!("window {window}"),
        SpaceDropTarget::Card { session, index } => format!("card of session {session} at {index}"),
        SpaceDropTarget::Desktop => "the desktop".into(),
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

/// Whether `pane` is the focused pane of `space`, the space shown: the row drawn as the selected pill.
fn active_pane(c: &Client, space: &str, pane: &str) -> bool {
    c.space_id.as_deref() == Some(space) && c.focus.current.as_deref() == Some(pane)
}
