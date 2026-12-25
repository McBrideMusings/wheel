//! The spaces sidebar: machine, session, tab. Pure geometry and rules: where each row is, where a dragged space or
//! pane would land, what a space's menu offers. The view draws it and the hidden check reads it.
use crate::layout::Rect;
use crate::menu::MenuItem;

/// The sidebar's width until the person drags its edge.
pub const WIDTH: f32 = crate::racks::desktop::SIDEBAR_WIDTH;
/// The narrowest and widest a dragged sidebar goes.
pub const MIN_WIDTH: f32 = 190.0;
pub const MAX_WIDTH: f32 = 480.0;
/// The width a drag to window x `x` gives, kept inside the limits.
pub fn width_at(x: f32) -> f32 {
    x.clamp(MIN_WIDTH, MAX_WIDTH)
}
/// The width of the strip centred on the sidebar's right edge that a press drags.
pub const EDGE_GRAB: f32 = 8.0;
/// A tab row's height: one space of a session.
pub const ROW_H: f32 = crate::racks::desktop::SIDEBAR_ROW;
pub const ROW_GAP: f32 = 2.0;
/// The sidebar's side padding.
pub const PAD: f32 = 10.0;
/// The top row's height: the traffic lights, the toggle, the ⌘ and the +.
pub const TOP_H: f32 = crate::header::HEIGHT;
/// The bottom row's height: the filter, New Session, Add Remote Host and Settings.
pub const FOOT_H: f32 = TOP_H;
/// A host's heading, and a session's divider under it.
pub const HOST_H: f32 = 26.0;
pub const SESSION_H: f32 = 26.0;
/// The room between a session's divider and its first tab, and under its last one.
pub const SESSION_GAP: f32 = 3.0;
/// The gap above a host group after the first.
pub const GROUP_GAP: f32 = 13.0;
/// A square on a host's heading (New Session and the fold) or a session's divider (New Tab and the
/// fold), shown while the pointer is over it.
pub const HEAD_BUTTON: f32 = 22.0;
/// A tab's stacked tiles: each pane behind the first, two at most, peeks this far above the one
/// before it and is narrower by this much on each side.
pub const STACK_STEP: f32 = 2.5;
pub const STACK_INSET: f32 = 2.0;
pub const STACK_BEHIND: usize = 2;
/// A square control in the top row.
pub const BUTTON: f32 = 28.0;
/// The ••• square at the right of a tab row, which opens the tab's menu.
pub const MORE_W: f32 = 24.0;
/// The gap between the sidebar and the grid.
pub const GAP: f32 = 8.0;
/// How far a press moves before it is a drag, as SpacePress counts it.
pub const DRAG_DISTANCE: f32 = 6.0;
/// The hover preview opens after this long over a row; it closes this long after leaving.
pub const PREVIEW_OPEN_MS: u64 = 250;
pub const PREVIEW_CLOSE_MS: u64 = 100;
pub const PREVIEW_W: f32 = 360.0;
pub const PREVIEW_GRID_H: f32 = 150.0;
/// A chip for a backgrounded pane in the preview: its height, the gap between chips, the widest
/// its name draws, and the `+N` chip's width.
pub const CHIP_H: f32 = 22.0;
pub const CHIP_GAP: f32 = 6.0;
pub const CHIP_NAME_MAX: f32 = 110.0;
const CHIP_MORE_W: f32 = 34.0;

/// How a pane of height `h` in the preview draws: its tile's size, whether its name fits under
/// it, and whether its reason does. A pane that needs you or stopped gives up its name before its
/// reason, so the reason is never the part that is cut.
pub fn preview_pane_fit(h: f32, pain: bool) -> (f32, bool, bool) {
    match (pain, h) {
        (_, h) if h >= 96. => (30., true, pain),
        (true, h) if h >= 48. => (22., false, true),
        (false, h) if h >= 62. => (28., true, false),
        _ => (22., false, false),
    }
}

/// The card's height: its padding, the name line, the grid, and the chip row when the tray holds panes.
pub fn preview_height(tray: bool) -> f32 {
    let rows = if tray { 3. } else { 2. };
    20. + 16. + PREVIEW_GRID_H + if tray { CHIP_H } else { 0. } + (rows - 1.) * 8. + 2.
}

/// A chip's width for `name`: the 15 pt tile, its gap, the name at about 6.3 pt a letter (cut at
/// `CHIP_NAME_MAX`) and the padding.
pub fn chip_width(name: &str) -> f32 {
    15. + 6. + (name.chars().count() as f32 * 6.3).min(CHIP_NAME_MAX) + 12.
}

/// How many of the chips with these `widths` fit one row of `avail` points; when some are left
/// out the `+N` chip takes room too.
pub fn chips_fit(widths: &[f32], avail: f32) -> usize {
    let row = |n: usize| widths[..n].iter().sum::<f32>() + CHIP_GAP * n.saturating_sub(1) as f32;
    if row(widths.len()) <= avail {
        return widths.len();
    }
    (0..widths.len()).rev().find(|&n| row(n) + if n > 0 { CHIP_GAP } else { 0. } + CHIP_MORE_W <= avail).unwrap_or(0)
}

#[cfg(test)]
mod preview_chip_tests {
    use super::*;
    #[test]
    fn a_pane_shows_what_its_height_allows() {
        assert_eq!(preview_pane_fit(150., true), (30., true, true));
        assert_eq!(preview_pane_fit(70., false), (28., true, false));
        assert_eq!(preview_pane_fit(70., true), (22., false, true));
        assert_eq!(preview_pane_fit(40., false), (22., false, false));
    }
    #[test]
    fn all_fit_or_a_more_chip_takes_room() {
        assert_eq!(chips_fit(&[80., 80.], 340.), 2);
        let w = [100.; 5]; // 5 chips need 524, so four would fit at 4*100+3*6 = 418 but not with +N
        let n = chips_fit(&w, 340.);
        assert!(n < 5 && widths_row(&w, n) + CHIP_GAP + CHIP_MORE_W <= 340.);
        assert_eq!(chips_fit(&[400.], 340.), 0);
    }
    fn widths_row(w: &[f32], n: usize) -> f32 {
        w[..n].iter().sum::<f32>() + CHIP_GAP * n.saturating_sub(1) as f32
    }
}

/// One tab as drawn: a space of a session.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub host: String,
    pub session: String,
    pub id: String,
    pub rect: Rect,
    pub more: Rect,
}

/// A session's divider.
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub host: String,
    pub session: String,
    pub rect: Rect,
}

/// What one host holds: its sessions in order, each with its tabs' space ids.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub host: String,
    /// The host this window is connected to: its tabs are dragged, renamed and closed here.
    pub here: bool,
    pub sessions: Vec<(String, Vec<String>)>,
    /// Folded: only the heading shows.
    pub collapsed: bool,
    /// The sessions folded to their divider.
    pub folded: Vec<String>,
}

/// The key a folded session goes by among a window's folds, beside the hosts'.
pub fn session_fold_key(host: &str, session: &str) -> String {
    format!("session:{host}:{session}")
}

/// The sidebar as placed: a heading per host, a divider per session, a row per tab, and New
/// Session under a host that has no session.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub hosts: Vec<(String, Rect)>,
    pub labels: Vec<Label>,
    /// The tabs of this window's host.
    pub rows: Vec<Row>,
    /// The tabs of every other host.
    pub away: Vec<Row>,
    /// The sessions of this window's host as a drag meets them: each one's divider and tabs.
    pub lists: Vec<DropCard>,
    /// The blocks of the other hosts, heading to last tab: nothing dragged lands there.
    pub elsewhere: Vec<Rect>,
    /// New Session under each unfolded host with no session, by host.
    pub new_sessions: Vec<(String, Rect)>,
    /// The height of everything listed, from the top of the list to the bottom of its last row.
    pub content: f32,
}

/// The buttons at the right end of a host's heading (New Session, then the fold) or of a session's
/// divider (New Tab, then the fold).
pub fn heading_buttons(heading: Rect) -> [Rect; 2] {
    let y = heading.y + (heading.h - HEAD_BUTTON) / 2.0;
    let fold = Rect { x: heading.x + heading.w - HEAD_BUTTON - 2.0, y, w: HEAD_BUTTON, h: HEAD_BUTTON };
    [Rect { x: fold.x - HEAD_BUTTON - 2.0, ..fold }, fold]
}

/// The tiles behind a tab's first pane tile, for a tab of `panes` panes with a `tile` point tile:
/// back first, each relative to the front tile's top left.
pub fn stack(panes: usize, tile: f32) -> Vec<Rect> {
    (1..=panes.saturating_sub(1).min(STACK_BEHIND)).rev()
        .map(|i| i as f32)
        .map(|i| Rect { x: i * STACK_INSET, y: -i * STACK_STEP, w: tile - 2.0 * i * STACK_INSET, h: tile })
        .collect()
}

/// The height of the list's window: between the top row and the bottom row.
pub fn list_height(sidebar: Rect) -> f32 {
    (sidebar.h - TOP_H - FOOT_H).max(0.0)
}

/// How far the list can scroll.
pub fn max_scroll(content: f32, sidebar: Rect) -> f32 {
    (content - list_height(sidebar)).max(0.0)
}

/// Whether `r` shows in the list's window of a sidebar at `sidebar`.
pub fn in_list(r: Rect, sidebar: Rect) -> bool {
    r.y + r.h > sidebar.y + TOP_H && r.y < sidebar.y + TOP_H + list_height(sidebar)
}

/// The top row's controls in a sidebar at `sidebar`: the toggle after the traffic lights, then
/// ⌘ and + at the right edge.
#[derive(Clone, Debug, PartialEq)]
pub struct Top {
    pub toggle: Rect,
    pub agents: Rect,
    pub palette: Rect,
    pub new: Rect,
    /// The ••• that stands for the two when Agents, left of them, would reach the toggle.
    pub more: Rect,
    pub collapsed: bool,
}

/// The bottom row's controls: the filter at the left edge; New Session, Add Remote Host and
/// Settings at the right. While filtering the field takes the row up to New Session.
#[derive(Clone, Debug, PartialEq)]
pub struct Foot {
    /// The filter's button, or its field while filtering.
    pub filter: Rect,
    pub new_session: Rect,
    pub add_host: Option<Rect>,
    pub settings: Option<Rect>,
}

pub fn foot(sidebar: Rect, filtering: bool) -> Foot {
    let y = sidebar.y + sidebar.h - FOOT_H + (FOOT_H - BUTTON) / 2.0;
    let at = |x: f32| Rect { x, y, w: BUTTON, h: BUTTON };
    let (left, right) = (sidebar.x + PAD, sidebar.x + sidebar.w - PAD);
    if filtering {
        let new_session = at(right - BUTTON);
        return Foot { filter: Rect { w: new_session.x - 6.0 - left, ..at(left) }, new_session, add_host: None, settings: None };
    }
    Foot { filter: at(left), new_session: at(right - 3.0 * BUTTON - 8.0), add_host: Some(at(right - 2.0 * BUTTON - 4.0)), settings: Some(at(right - BUTTON)) }
}

/// The ••• menu a narrow sidebar's top row opens: its ids and titles, top to bottom.
pub const MORE_ITEMS: [(&str, &str); 2] = [("palette", "Command Palette"), ("new", "New Space")];

pub const MORE_MENU_W: f32 = 170.0;

/// Where that menu opens: under the ••• button, over the grid.
pub fn more_menu(sidebar: Rect) -> Rect {
    let more = top(sidebar).more;
    Rect { x: more.x + 1.0, y: more.y + more.h + 4.0, w: MORE_MENU_W, h: MORE_ITEMS.len() as f32 * MENU_ROW_H + 8.0 }
}

/// The bytes of `name` that hold `query`, ignoring case; none for an empty query or no match.
pub fn match_range(name: &str, query: &str) -> Option<std::ops::Range<usize>> {
    if query.is_empty() {
        return None;
    }
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    name.char_indices().find_map(|(start, _)| {
        let mut rest = name[start..].char_indices();
        let mut end = start;
        for q in query.chars() {
            let (i, c) = rest.next()?;
            if lower(c) != lower(q) {
                return None;
            }
            end = start + i + c.len_utf8();
        }
        Some(start..end)
    })
}

/// `sections` cut to what holds `query`: a matching host keeps everything, a matching session its
/// tabs, else a session keeps its matching tabs. Folds are open while filtering.
pub fn filtered(sections: Vec<Section>, query: &str, host: impl Fn(&str) -> String, session: impl Fn(&str, &str) -> String, tab: impl Fn(&str, &str) -> String) -> Vec<Section> {
    if query.is_empty() {
        return sections;
    }
    let hit = |name: String| match_range(&name, query).is_some();
    sections.into_iter().filter_map(|mut s| {
        s.collapsed = false;
        s.folded.clear();
        if hit(host(&s.host)) {
            return Some(s);
        }
        let key = s.host.clone();
        s.sessions = std::mem::take(&mut s.sessions).into_iter().filter_map(|(id, tabs)| {
            if hit(session(&key, &id)) {
                return Some((id, tabs));
            }
            let tabs: Vec<String> = tabs.into_iter().filter(|t| hit(tab(&key, t))).collect();
            (!tabs.is_empty()).then_some((id, tabs))
        }).collect();
        (!s.sessions.is_empty()).then_some(s)
    }).collect()
}

pub fn top(sidebar: Rect) -> Top {
    let y = sidebar.y + (TOP_H - BUTTON) / 2.0;
    let at = |x: f32| Rect { x, y, w: BUTTON, h: BUTTON };
    let right = sidebar.x + sidebar.w - PAD;
    let toggle = at(sidebar.x + crate::header::toggle_x());
    let palette = at(right - 2.0 * BUTTON - 4.0);
    let agents = at(palette.x - BUTTON - 4.0);
    let collapsed = agents.x < toggle.x + toggle.w + 4.0;
    Top {
        collapsed,
        // The Agents button stays while ⌘ and + fold into the •••: it takes ⌘'s place then.
        agents: if collapsed { palette } else { agents },
        toggle,
        new: at(right - BUTTON),
        palette,
        more: at(right - BUTTON),
    }
}

/// Place `sections` in a sidebar at `sidebar`, top to bottom under the top row, the list scrolled up by `scroll`.
pub fn layout(sections: &[Section], sidebar: Rect, scroll: f32) -> Layout {
    let (x, w) = (sidebar.x + PAD, sidebar.w - 2.0 * PAD);
    let top = sidebar.y + TOP_H;
    let mut y = top - scroll;
    let mut out = Layout { hosts: vec![], labels: vec![], rows: vec![], away: vec![], lists: vec![], elsewhere: vec![], new_sessions: vec![], content: 0.0 };
    for (i, section) in sections.iter().enumerate() {
        if i > 0 {
            y += GROUP_GAP;
        }
        let head = y;
        out.hosts.push((section.host.clone(), Rect { x, y, w, h: HOST_H }));
        y += HOST_H;
        if !section.collapsed && section.sessions.is_empty() {
            out.new_sessions.push((section.host.clone(), Rect { x, y, w, h: ROW_H }));
            y += ROW_H + ROW_GAP;
        }
        for (session, tabs) in section.sessions.iter().filter(|_| !section.collapsed) {
            let label = Rect { x, y, w, h: SESSION_H };
            out.labels.push(Label { host: section.host.clone(), session: session.clone(), rect: label });
            y += SESSION_H + SESSION_GAP;
            let tabs: &[String] = if section.folded.contains(session) { &[] } else { tabs };
            let mut list = DropCard { session: session.clone(), frame: label, rows: vec![], spaces: vec![] };
            for id in tabs {
                let rect = Rect { x, y, w, h: ROW_H };
                let more = Rect { x: x + w - MORE_W - 4.0, y: y + (ROW_H - MORE_W) / 2.0, w: MORE_W, h: MORE_W };
                let row = Row { host: section.host.clone(), session: session.clone(), id: id.clone(), rect, more };
                if section.here {
                    list.frame.h = rect.y + rect.h - label.y;
                    list.rows.push(rect);
                    list.spaces.push(id.clone());
                    out.rows.push(row);
                } else {
                    out.away.push(row);
                }
                y += ROW_H + ROW_GAP;
            }
            if section.here {
                out.lists.push(list);
            }
            y += SESSION_GAP;
        }
        if !section.here {
            out.elsewhere.push(Rect { x: sidebar.x, y: head, w: sidebar.w, h: y - head });
        }
    }
    out.content = y + scroll - top;
    out
}

pub fn contains(r: Rect, x: f32, y: f32) -> bool {
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

/// The list's window in a sidebar at `sidebar`: between the top row and the bottom row.
pub fn list_rect(sidebar: Rect) -> Rect {
    Rect { x: sidebar.x, y: sidebar.y + TOP_H, w: sidebar.w, h: list_height(sidebar) }
}

/// The space under a point: the point is in the list's window (never over the top row or the
/// bottom row) and on the space's tab row.
pub fn space_at(rows: &[Row], sidebar: Rect, x: f32, y: f32) -> Option<&Row> {
    contains(list_rect(sidebar), x, y).then(|| rows.iter().find(|r| contains(r.rect, x, y))).flatten()
}

/// The insertion bar's place for a drop at `index` while `dragged` is held in `held`, or none
/// where the drop changes nothing: just before or just after the dragged item itself
/// (SpaceDropping.barIndex).
pub fn bar_index(index: usize, held: &[String], dragged: &str) -> Option<usize> {
    match held.iter().position(|id| id == dragged) {
        Some(at) if index == at || index == at + 1 => None,
        _ => Some(index),
    }
}

/// The `index` a `session_move` takes for a drop at `index` counted in the list as it stands:
/// inserting past the space's own slot shifts the others up by one once it is taken out
/// (AppModel.place).
pub fn move_index(index: usize, held: &[String], dragged: &str) -> usize {
    match held.iter().position(|id| id == dragged) {
        Some(was) if was < index => index - 1,
        _ => index,
    }
}

/// Where the bar is drawn for a drop at `bar` among a session's tabs: over the top edge of that
/// row, or under the last row's bottom edge.
pub fn bar_rect(list: &DropCard, bar: usize) -> Option<Rect> {
    let first = list.rows.first()?;
    let y = match list.rows.get(bar) {
        Some(row) => row.y - 1.0,
        None => list.rows.last().map(|r| r.y + r.h + 1.0)?,
    };
    Some(Rect { x: first.x, y: y - 1.0, w: first.w, h: 3.0 })
}

/// Where a session's divider dropped at `y` goes among the host's `labels` (top to bottom): the
/// bar goes above the first divider whose middle is below `y`, else after the last.
pub fn session_index_above(labels: &[Label], y: f32) -> usize {
    labels.iter().position(|l| y < l.rect.y + l.rect.h / 2.0).unwrap_or(labels.len())
}

fn host_labels(layout: &Layout, host: &str) -> Vec<Label> {
    layout.labels.iter().filter(|l| l.host == host).cloned().collect()
}

/// The slot a session of `host` dropped at (`x`, `y`) takes; none outside the list and over
/// another host's block, where releasing moves nothing.
pub fn session_drop_index(layout: &Layout, sidebar: Rect, host: &str, x: f32, y: f32) -> Option<usize> {
    let at = layout.hosts.iter().position(|(h, _)| h == host)?;
    let top = layout.hosts[at].1.y;
    let below = layout.hosts.get(at + 1).is_some_and(|(_, next)| y >= next.y - GROUP_GAP);
    (contains(list_rect(sidebar), x, y) && y >= top && !below).then(|| session_index_above(&host_labels(layout, host), y))
}

/// Where the bar is drawn for a session of `host` dropped at `index`: over the top edge of that
/// session's divider, or under the last session's last tab (its divider when it lists none).
pub fn session_bar_rect(layout: &Layout, host: &str, index: usize) -> Option<Rect> {
    let labels = host_labels(layout, host);
    let first = labels.first()?;
    let y = match labels.get(index) {
        Some(l) => l.rect.y - 1.0,
        None => {
            let last = labels.last()?;
            let tabs = layout.rows.iter().chain(&layout.away).filter(|r| r.host == host && r.session == last.session);
            tabs.map(|r| r.rect.y + r.rect.h).fold(last.rect.y + last.rect.h, f32::max) + 1.0
        }
    };
    Some(Rect { x: first.rect.x, y: y - 1.0, w: first.rect.w, h: 3.0 })
}

/// A space held by its row (SpaceDrag): nothing moves until it is released.
#[derive(Clone, Debug, PartialEq)]
pub struct SpaceDrag {
    pub space: String,
    /// Whether a held mouse button drives it; the debug route's drags have none.
    pub by_pointer: bool,
    pub target: Option<SpaceDropTarget>,
    /// Where the pointer is in the window the drag started in.
    pub at: (f32, f32),
    /// Where the pointer is on screen (top left origin), once the windows are measured.
    pub screen: Option<(f32, f32)>,
    /// The window the pointer is in and where in it.
    pub chip: Option<(String, (f32, f32))>,
}

/// Where releasing a dragged space would put it (SpaceDropping.SpaceDropTarget).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpaceDropTarget {
    /// Between the tabs of one session in `window`'s sidebar: `index` counts that session's rows
    /// above the bar, in the list as it was before the drag. No `session` is the one the window shows.
    Sidebar { window: String, session: Option<String>, index: usize },
    /// A window's body: the space goes to the end of the window's session.
    Window(String),
    /// A session's card in the menu bar popover: `index` counts the card's rows above the bar.
    Card { session: String, index: usize },
    /// No Wheel window under the pointer: the space opens in a little window.
    Desktop,
    /// Over another host's tabs: releasing does nothing.
    Nothing,
}

/// A main window as the pointer meets it, in screen points with the origin at the top left of
/// the main screen (DropWindow).
#[derive(Clone, Debug, PartialEq)]
pub struct DropWindow {
    pub id: String,
    pub frame: Rect,
    /// The sidebar's rectangle while the window shows it.
    pub sidebar: Option<Rect>,
    /// The sidebar's tab rows, top to bottom: what a dragged pane lands on.
    pub rows: Vec<Rect>,
    /// The sidebar's sessions, top to bottom: where a dragged space lands between their tabs.
    pub lists: Vec<DropCard>,
    /// The sidebar's blocks of other hosts.
    pub elsewhere: Vec<Rect>,
    /// The part of the sidebar the list shows; a point over the top row or the bottom row is on no space.
    pub list: Rect,
    /// A little window: under the pointer it takes nothing, and a space drag passes through it.
    pub little: bool,
    /// The spaces of the sidebar's rows in order; while it is hidden, of the window's session.
    pub spaces: Vec<String>,
    /// The space its grid shows; none while that space is away in a little window.
    pub shown: Option<String>,
    /// The panes its grid draws, bottom layer first: the grid, then each card over it.
    pub layers: Vec<DropLayer>,
}

/// One layer of a window's grid as a pane drop meets it: a card's frame (none for the grid) and
/// the panes in it, in screen points.
#[derive(Clone, Debug, PartialEq)]
pub struct DropLayer {
    pub card: Option<Rect>,
    pub panes: Vec<(String, Rect)>,
}

/// A card in the popover: one session's spaces (DropCard).
#[derive(Clone, Debug, PartialEq)]
pub struct DropCard {
    pub session: String,
    pub frame: Rect,
    pub rows: Vec<Rect>,
    /// The space of each row.
    pub spaces: Vec<String>,
}

/// The menu bar popover while it is open (DropPopover).
#[derive(Clone, Debug, PartialEq)]
pub struct DropPopover {
    pub frame: Rect,
    pub cards: Vec<DropCard>,
}

/// The bar goes above the first rectangle whose middle is below `y`, else after the last.
fn index_above(rows: &[Rect], y: f32) -> usize {
    rows.iter().position(|r| y < r.y + r.h / 2.0).unwrap_or(rows.len())
}

/// What releasing at (`x`, `y`) would do (SpaceDropping.target). `windows` runs front to back
/// and the first under the pointer decides; the popover, when open, is in front of them all.
pub fn space_target(x: f32, y: f32, windows: &[DropWindow], popover: Option<&DropPopover>) -> SpaceDropTarget {
    if let Some(popover) = popover.filter(|p| contains(p.frame, x, y)) {
        // Between the cards the nearer one is the intent.
        let card = popover.cards.iter().find(|c| contains(c.frame, x, y))
            .or_else(|| popover.cards.iter().min_by(|a, b| (a.frame.y + a.frame.h / 2.0 - y).abs().total_cmp(&(b.frame.y + b.frame.h / 2.0 - y).abs())));
        if let Some(card) = card {
            return SpaceDropTarget::Card { session: card.session.clone(), index: index_above(&card.rows, y) };
        }
    }
    let Some(window) = windows.iter().find(|w| !w.little && contains(w.frame, x, y)) else { return SpaceDropTarget::Desktop };
    match window.sidebar {
        Some(bar) if contains(bar, x, y) && contains(window.list, x, y) => {
            if window.elsewhere.iter().any(|r| contains(*r, x, y)) {
                return SpaceDropTarget::Nothing;
            }
            // Between two sessions the nearer one is the intent, never one across another host.
            let off = |r: Rect| (r.y - y).max(y - r.y - r.h).max(0.0);
            let across = |r: Rect| window.elsewhere.iter().any(|e| e.y >= r.y + r.h && e.y < y);
            match window.lists.iter().filter(|l| !across(l.frame)).min_by(|a, b| off(a.frame).total_cmp(&off(b.frame))) {
                Some(list) => SpaceDropTarget::Sidebar { window: window.id.clone(), session: Some(list.session.clone()), index: index_above(&list.rows, y) },
                None => SpaceDropTarget::Window(window.id.clone()),
            }
        }
        _ => SpaceDropTarget::Window(window.id.clone()),
    }
}

/// The words under a space drag (SpaceDropping.hint).
pub fn space_hint(target: &SpaceDropTarget, space: &str, session_name: impl Fn(&str) -> String, window_title: impl Fn(&str) -> String) -> String {
    match target {
        SpaceDropTarget::Sidebar { window, .. } => format!("Place “{space}” here in “{}”", window_title(window)),
        SpaceDropTarget::Window(window) => format!("Move “{space}” to “{}”", window_title(window)),
        SpaceDropTarget::Card { session, .. } => format!("Move “{space}” to the “{}” session", session_name(session)),
        SpaceDropTarget::Desktop => format!("Release to open “{space}” in a little window"),
        SpaceDropTarget::Nothing => format!("“{space}” stays on its machine"),
    }
}

/// What a drop at `index` among `held` (or at the end, for none) sends: none when it changes
/// nothing, beside the space's own slot or on a list already ending with it; else the
/// `session_move` index (none for the end).
pub fn drop_move(index: Option<usize>, held: &[String], space: &str) -> Option<Option<usize>> {
    match index {
        Some(i) => bar_index(i, held, space).map(|_| Some(move_index(i, held, space))),
        None => (held.last().map(String::as_str) != Some(space)).then_some(None),
    }
}

/// Where a little window opened by a drop on the desktop goes: its content centred on the drop,
/// which is the preview card's centre.
pub fn little_origin(x: f32, y: f32, size: (f32, f32)) -> (f32, f32) {
    (x - size.0 / 2.0, y - size.1 / 2.0)
}

/// The preview card that follows a space dragged over the desktop (SpaceCardView).
pub const CARD_W: f32 = 230.0;
pub const CARD_H: f32 = 150.0;
/// Where the chip window sits from the pointer: right of it and below it (DragChipWindow).
pub const CHIP_OFFSET: f32 = 12.0;
/// How long a pane must be held over another space's tab or row before that space shows.
pub const HOLD_SECONDS: f64 = 0.55;

/// The preview card's frame, centred on the pointer, in screen points with a top left origin.
pub fn card_frame(x: f32, y: f32) -> Rect {
    Rect { x: x - CARD_W / 2.0, y: y - CARD_H / 2.0, w: CARD_W, h: CARD_H }
}

/// The chip window's top left: right of and below the pointer, kept inside `screen` (the
/// pointer's screen's visible frame, top left origin) as DragChipWindow.follow clamps it.
pub fn chip_origin(x: f32, y: f32, size: (f32, f32), screen: Rect) -> (f32, f32) {
    let ox = (x + CHIP_OFFSET).min(screen.x + screen.w - size.0).max(screen.x);
    let oy = (y + CHIP_OFFSET).min(screen.y + screen.h - size.1).max(screen.y);
    (ox, oy)
}

/// A pane held by its header (PaneMove.swift's PaneDrag): its drop zones in its own space are
/// `drop` (grid_drop.rs); anywhere else, in any window or on the desktop, `away`.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneDrag {
    pub pane: String,
    pub label: String,
    pub away: Option<PaneAway>,
    /// Where it docks in its own space; never set together with `away`.
    pub drop: Option<crate::grid_drop::GridDrop>,
    /// Where the pointer is, and where in the header it took hold.
    pub at: (f32, f32),
    pub grab: (f32, f32),
    /// The pointer drives it, across every window and the desktop; the debug route names targets.
    pub by_pointer: bool,
    /// The pointer on screen, once the windows are measured.
    pub screen: Option<(f32, f32)>,
}

/// Where a pane dragged out of its space lands (WheelKit's PaneAway).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneAway {
    /// On the `dir` side of `pane` in `space`, another space's grid.
    Beside { pane: String, dir: wheel_proto::Dir, space: String },
    /// The end of `space`.
    End(String),
    /// A new space in `window`.
    NewSpace(String),
    /// No window under the pointer: a new space in a little window.
    Desktop,
}

/// What the pointer over the windows does with a dragged pane (AppModel.awayTarget).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneTarget {
    /// A drop away from its space, and the window and space a hold over a tab or row would show.
    Away(PaneAway, Option<(String, String)>),
    /// The grid of `window`, which shows the pane's own space: the drop zones there decide.
    Home(String),
    Nothing,
}

/// What releasing a pane of space `home` at (`x`, `y`) would do. `windows` runs front to back;
/// the popover, when open, is in front of them all.
pub fn pane_target(x: f32, y: f32, windows: &[DropWindow], popover: Option<&DropPopover>, pane: &str, home: Option<&str>) -> PaneTarget {
    if let Some(popover) = popover.filter(|p| contains(p.frame, x, y)) {
        for card in &popover.cards {
            for (space, row) in card.spaces.iter().zip(&card.rows) {
                if Some(space.as_str()) != home && contains(*row, x, y) {
                    return PaneTarget::Away(PaneAway::End(space.clone()), None);
                }
            }
        }
        return PaneTarget::Nothing;
    }
    let Some(window) = windows.iter().find(|w| contains(w.frame, x, y)) else { return PaneTarget::Away(PaneAway::Desktop, None) };
    // A little window's own grid is its drop zones' when it shows the pane's space; else nothing.
    if window.little {
        return if window.shown.is_some() && window.shown.as_deref() == home { PaneTarget::Home(window.id.clone()) } else { PaneTarget::Nothing };
    }
    if window.sidebar.is_some_and(|r| contains(r, x, y)) {
        // The top row and the bottom row are on no space.
        if !contains(window.list, x, y) || window.elsewhere.iter().any(|r| contains(*r, x, y)) {
            return PaneTarget::Nothing;
        }
        for (space, slot) in window.spaces.iter().zip(&window.rows) {
            if contains(*slot, x, y) {
                return if Some(space.as_str()) == home { PaneTarget::Nothing } else { PaneTarget::Away(PaneAway::End(space.clone()), Some((window.id.clone(), space.clone()))) };
            }
        }
        return PaneTarget::Away(PaneAway::NewSpace(window.id.clone()), None);
    }
    let Some(shown) = window.shown.clone() else { return PaneTarget::Nothing };
    if Some(shown.as_str()) == home {
        return PaneTarget::Home(window.id.clone());
    }
    // A card floats over the grid: over one, the pane takes a side of the card's pane there only
    // in that side's edge zone; over the grid, the side nearest the pointer.
    if let Some(card) = window.layers.iter().rev().find(|l| l.card.is_some_and(|c| contains(c, x, y))) {
        return match card.panes.iter().find(|(_, r)| contains(*r, x, y)) {
            Some((target, rect)) if target != pane => match crate::grid_drop::zone(x, y, *rect) {
                crate::grid_drop::Zone::Edge(dir) => PaneTarget::Away(PaneAway::Beside { pane: target.clone(), dir, space: shown }, None),
                crate::grid_drop::Zone::Center => PaneTarget::Nothing,
            },
            _ => PaneTarget::Nothing,
        };
    }
    match window.layers.first().filter(|l| l.card.is_none()).and_then(|l| l.panes.iter().find(|(_, r)| contains(*r, x, y))) {
        Some((target, rect)) if target != pane => PaneTarget::Away(PaneAway::Beside { pane: target.clone(), dir: crate::grid_drop::nearest_side(x, y, *rect), space: shown }, None),
        _ => PaneTarget::Nothing,
    }
}

/// The words under a pane drag (PaneAway.hint).
pub fn pane_hint(away: &PaneAway, pane: &str, space_name: impl Fn(&str) -> Option<String>, window_title: impl Fn(&str) -> String) -> String {
    match away {
        PaneAway::Beside { pane: target, dir, space } => format!("Dock “{pane}” on the {} of {target} in “{}”", crate::grid_drop::Zone::Edge(*dir).label(), space_name(space).unwrap_or_else(|| space.clone())),
        PaneAway::End(space) => format!("Move “{pane}” to the end of “{}”", space_name(space).unwrap_or_else(|| space.clone())),
        PaneAway::NewSpace(window) => format!("Move “{pane}” into a new space in “{}”", window_title(window)),
        PaneAway::Desktop => format!("Release to move “{pane}” into a new space in a little window"),
    }
}

/// What right-clicking a space offers: Rename and New Pane; Move to Session › (every other session,
/// then New Session) and Open in Little Window (Go to Little Window while one is open, `little`);
/// Close Other Spaces… while its session holds others and Close Space. `sessions` is (id, name);
/// `held` is the home session's spaces in order. The keys and a drag reorder spaces, not this menu.
pub fn menu(home: Option<&str>, sessions: &[(String, String)], held: &[String], little: bool) -> Vec<MenuItem> {
    let mut items = vec![
        MenuItem::new("rename", "Rename Space…", 0),
        MenuItem::new("new-pane", "New Pane", 0),
        MenuItem::new("move", "Move to Session", 1).submenu(tab_move_menu(home, sessions)),
        MenuItem::new("little", if little { "Go to Little Window" } else { "Open in Little Window" }, 1),
    ];
    if held.len() > 1 {
        items.push(MenuItem::new("close-others", "Close Other Spaces…", 2).destructive());
    }
    items.push(MenuItem::new("close", "Close Space", 2).destructive());
    items
}

/// A title-row tab's menu. `muted`: the space sends no pushes; `unread`: a pane of it reads done
/// and wheeld can mark it read; `can_mute`: wheeld can mute a space.
pub fn tab_menu(space: &str, held: &[String], muted: bool, unread: bool, can_mute: bool) -> Vec<MenuItem> {
    let item = |id: &str, title: &str, enabled: bool, section: u8, destructive: bool| MenuItem { id: id.to_owned(), title: title.to_owned(), enabled, section, destructive, children: vec![] };
    let index = held.iter().position(|id| id == space);
    vec![
        item("rename", "Rename Tab…", true, 0, false),
        item("push", if muted { "Unmute Tab" } else { "Mute Tab" }, can_mute, 0, false),
        item("read", "Mark as Read", unread, 0, false),
        item("left", "Move Left", index.is_some_and(|i| i > 0), 1, false),
        item("right", "Move Right", index.is_some_and(|i| i + 1 < held.len()), 1, false),
        item("move", "Move to Session ›", true, 1, false),
        item("close", "Close", true, 2, true),
    ]
}

/// What a tab menu's Move to Session opens in its place.
pub fn tab_move_menu(home: Option<&str>, sessions: &[(String, String)]) -> Vec<MenuItem> {
    let item = |id: String, title: String, section: u8| MenuItem::new(id, title, section);
    sessions.iter().filter(|(id, _)| Some(id.as_str()) != home).map(|(id, name)| item(format!("session:{id}"), name.clone(), 0))
        .chain([item("new-session".into(), "New Session".into(), 1)])
        .collect()
}

/// A session's menu in the session picker: the session at `index` of `count` on a host that is `up`.
pub fn session_menu(index: usize, count: usize, up: bool) -> Vec<MenuItem> {
    let item = |id: &str, title: &str, enabled: bool, section: u8, destructive: bool| MenuItem { id: id.to_owned(), title: title.to_owned(), enabled: enabled && up, section, destructive, children: vec![] };
    vec![
        item("new-tab", "New Tab in Session…", true, 0, false),
        item("rename", "Rename Session…", true, 0, false),
        item("up", "Move Session Up", index > 0, 1, false),
        item("down", "Move Session Down", index + 1 < count, 1, false),
        item("close", "Close Session", true, 2, true),
    ]
}

/// A remote host's menu in the session picker: Remove Host takes it off this app's list.
/// A remote host's menu. `update` is None when this app cannot run the host's staged version (see
/// `directory::Group::update`); else whether that version differs from the running one, which
/// names the item for what it does. Restart Server waits while the host is down or restarting.
pub fn host_menu(update: Option<bool>, up: bool, restarting: bool) -> Vec<MenuItem> {
    let mut items = vec![];
    if let Some(differs) = update {
        let title = if restarting { "Restarting…" } else if differs { "Restart to Update" } else { "Restart Server" };
        items.push(MenuItem::new("update", title, 0).enabled(up && !restarting));
    }
    items.push(MenuItem::new("remove", "Remove Host", 1).destructive());
    items
}

/// What a machine's heading says about its link, beside its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostMark {
    /// The first try after launch or a dropped link is under way.
    Connecting,
    Restarting,
    Unreachable,
    /// A newer version waits on a machine that still opens: the mark is a button that runs it.
    Update,
    /// This Mac's wheeld is too old to open: the mark is a button that restarts it into the app's.
    MustUpdate,
    /// Its wheeld is at another compatibility level than this app, older or newer.
    OtherLevel { older: bool },
}

impl HostMark {
    /// `behind`: the (wheeld, app) compatibility levels when they differ. `local`: this Mac, whose
    /// newer wheeld the app carries, so it updates from any older level.
    pub fn of(local: bool, up: bool, restarting: bool, failed: bool, behind: Option<(u32, u32)>, update: bool) -> Option<Self> {
        match (restarting, up, behind) {
            (true, ..) => Some(Self::Restarting),
            (_, true, _) => update.then_some(Self::Update),
            (_, _, Some((server, client))) if local && server < client => Some(Self::MustUpdate),
            (_, _, Some((server, client))) => Some(Self::OtherLevel { older: server < client }),
            _ if failed => Some(Self::Unreachable),
            _ => Some(Self::Connecting),
        }
    }
    /// The tooltip.
    pub fn words(self) -> &'static str {
        match self {
            Self::Connecting => "Connecting…",
            Self::Restarting => "Restarting…",
            Self::Unreachable => "Not connected",
            Self::Update | Self::MustUpdate => "Restart to Update",
            Self::OtherLevel { older: true } => "Needs a deploy",
            Self::OtherLevel { older: false } => "This app needs an update",
        }
    }
}

/// The menu's width and the height of each of its rows.
pub const MENU_W: f32 = 240.0;
pub const MENU_ROW_H: f32 = 24.0;

/// An inline rename (InlineName): the draft and the refusal under it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rename {
    /// The space renamed, or the space holding `pane` when a pane is.
    pub space: String,
    pub pane: Option<String>,
    pub draft: String,
    pub error: Option<String>,
    /// The `space_rename` sent and not yet answered.
    pub req: Option<u64>,
}

/// Why a name is refused before it is sent (AppModel.renameSpace), or the trimmed name to send.
pub fn rename_check(text: &str, connected: bool, pane: bool) -> Result<String, String> {
    let name = text.trim();
    // An empty pane name clears it, and the pane reads its title again.
    if name.is_empty() && !pane {
        return Err("A space needs a name.".into());
    }
    if !connected {
        return Err("Not connected to wheeld.".into());
    }
    Ok(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_menu_offers_restart_only_where_the_app_can_run_the_staged_version() {
        let titles = |items: Vec<MenuItem>| items.into_iter().map(|i| (i.title, i.enabled)).collect::<Vec<_>>();
        assert_eq!(titles(host_menu(None, true, false)), [("Remove Host".to_owned(), true)]);
        assert_eq!(titles(host_menu(Some(true), true, false))[0], ("Restart to Update".to_owned(), true));
        assert_eq!(titles(host_menu(Some(false), true, false))[0], ("Restart Server".to_owned(), true));
        assert_eq!(titles(host_menu(Some(true), true, true))[0], ("Restarting…".to_owned(), false));
        assert_eq!(titles(host_menu(Some(true), false, false))[0], ("Restart to Update".to_owned(), false));
    }

    fn ids(n: usize) -> Vec<String> {
        (1..=n).map(|i| format!("s{i}")).collect()
    }
    #[test]
    fn a_dragged_width_stays_between_the_limits() {
        assert_eq!(width_at(10.), MIN_WIDTH);
        assert_eq!(width_at(320.), 320.);
        assert_eq!(width_at(2000.), MAX_WIDTH);
    }

    #[test]
    fn a_tab_menu_offers_only_the_moves_and_marks_that_apply() {
        let held = ids(2);
        let items = tab_menu("s1", &held, false, false, true);
        assert_eq!(items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["rename", "push", "read", "left", "right", "move", "close"]);
        let on = |items: &[MenuItem], id: &str| items.iter().any(|i| i.id == id && i.enabled);
        assert!(!on(&items, "read") && !on(&items, "left") && on(&items, "right") && on(&items, "push"));
        let muted = tab_menu("s2", &held, true, true, false);
        assert!(muted.iter().any(|i| i.title == "Unmute Tab" && !i.enabled));
        assert!(on(&muted, "read") && on(&muted, "left") && !on(&muted, "right"));
    }

    #[test]
    fn a_session_menu_moves_within_the_list_and_is_off_on_a_host_that_is_down() {
        let items = session_menu(0, 2, true);
        assert_eq!(items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["new-tab", "rename", "up", "down", "close"]);
        assert_eq!(items.iter().filter(|i| i.enabled).map(|i| i.id.as_str()).collect::<Vec<_>>(), ["new-tab", "rename", "down", "close"]);
        assert!(session_menu(1, 2, false).iter().all(|i| !i.enabled));
    }

    fn bar() -> Rect {
        Rect { x: 0., y: 0., w: WIDTH, h: 600. }
    }
    fn one_host(spaces: &[String]) -> Vec<Section> {
        vec![Section { host: "local".into(), here: true, sessions: vec![("n1".into(), spaces.to_vec())], collapsed: false, folded: vec![] }]
    }
    fn rows(spaces: &[String], sidebar: Rect) -> Vec<Row> {
        layout(&one_host(spaces), sidebar, 0.).rows
    }
    fn two_sessions() -> Layout {
        let mut sections = one_host(&ids(2));
        sections[0].sessions.push(("n2".into(), vec!["s3".into()]));
        layout(&sections, bar(), 0.)
    }

    #[test]
    fn a_host_holds_a_divider_per_session_and_one_row_per_tab() {
        let placed = two_sessions();
        assert_eq!(placed.hosts[0].1, Rect { x: PAD, y: TOP_H, w: WIDTH - 2. * PAD, h: HOST_H });
        assert_eq!(placed.labels.iter().map(|l| l.session.as_str()).collect::<Vec<_>>(), ["n1", "n2"]);
        assert_eq!(placed.labels[0].rect.y, TOP_H + HOST_H);
        let rows = &placed.rows;
        assert_eq!(rows.iter().map(|r| (r.session.as_str(), r.id.as_str())).collect::<Vec<_>>(), [("n1", "s1"), ("n1", "s2"), ("n2", "s3")]);
        assert_eq!(rows[0].rect.y, placed.labels[0].rect.y + SESSION_H + SESSION_GAP);
        assert_eq!(rows[1].rect.y, rows[0].rect.y + 30. + ROW_GAP);
        assert!(placed.labels[1].rect.y >= rows[1].rect.y + ROW_H && rows[2].rect.y > placed.labels[1].rect.y);
        assert!(rows[1].more.x + rows[1].more.w <= rows[1].rect.x + rows[1].rect.w);
        assert!(placed.new_sessions.is_empty());
        assert_eq!(space_at(rows, bar(), 20., rows[0].rect.y + 2.).map(|r| r.id.as_str()), Some("s1"));
        assert_eq!(space_at(rows, bar(), 20., placed.labels[1].rect.y + 2.), None);
        assert_eq!(placed.lists.iter().map(|l| (l.session.as_str(), l.spaces.len())).collect::<Vec<_>>(), [("n1", 2), ("n2", 1)]);
    }

    #[test]
    fn scrolling_moves_the_list_and_the_scroll_range_is_the_overflow() {
        let sections = one_host(&ids(24));
        let still = layout(&sections, bar(), 0.);
        let moved = layout(&sections, bar(), 100.);
        assert_eq!(moved.rows[0].rect.y, still.rows[0].rect.y - 100.);
        assert_eq!(moved.content, still.content);
        assert_eq!(max_scroll(still.content, bar()), still.content - list_height(bar()));
        assert_eq!(max_scroll(10., bar()), 0.);
        let end = layout(&sections, bar(), max_scroll(still.content, bar()));
        let last = end.rows.last().unwrap().rect;
        assert_eq!(last.y + last.h + ROW_GAP + SESSION_GAP, TOP_H + list_height(bar()));
        assert!(in_list(last, bar()) && !in_list(still.rows.last().unwrap().rect, bar()));
    }

    #[test]
    fn another_host_lists_its_sessions_and_tabs_apart_from_this_ones() {
        let mut sections = one_host(&ids(1));
        sections.push(Section { host: "mac2".into(), here: false, sessions: vec![("a".into(), vec!["s1".into(), "s9".into()])], collapsed: false, folded: vec![] });
        let placed = layout(&sections, bar(), 0.);
        assert_eq!(placed.hosts.len(), 2);
        assert!(placed.hosts[1].1.y > placed.rows[0].rect.y);
        assert_eq!((placed.rows.len(), placed.away.len(), placed.labels.len()), (1, 2, 2));
        assert_eq!(placed.away[1].rect.y, placed.away[0].rect.y + ROW_H + ROW_GAP);
        // Another host's tabs take no drop.
        assert_eq!(placed.lists.len(), 1);
    }

    #[test]
    fn a_tab_stacks_a_tile_per_further_pane_two_at_most() {
        assert!(stack(0, 20.).is_empty() && stack(1, 20.).is_empty());
        assert_eq!(stack(2, 20.), vec![Rect { x: 2., y: -2.5, w: 16., h: 20. }]);
        assert_eq!(stack(7, 20.), vec![Rect { x: 4., y: -5., w: 12., h: 20. }, Rect { x: 2., y: -2.5, w: 16., h: 20. }]);
    }

    #[test]
    fn the_top_row_holds_the_toggle_and_two_buttons_inside_48pt() {
        let t = top(bar());
        assert!(t.toggle.x >= crate::header::LIGHTS_W && t.toggle.x + t.toggle.w < t.palette.x);
        assert!(t.toggle.x + t.toggle.w < t.agents.x && t.agents.x + t.agents.w < t.palette.x, "the Agents button sits between the toggle and ⌘");
        let narrow = top(Rect { x: 0., y: 0., w: MIN_WIDTH, h: 600. });
        assert!(!t.collapsed && narrow.collapsed, "the narrowest sidebar folds the two into one button");
        assert!(narrow.toggle.x + narrow.toggle.w < narrow.more.x, "the narrowest sidebar keeps its buttons apart");
        assert!(narrow.toggle.x + narrow.toggle.w < narrow.agents.x && narrow.agents.x + narrow.agents.w < narrow.more.x, "the Agents button stays beside the •••");
        assert!(!top(Rect { x: 0., y: 0., w: 222., h: 600. }).collapsed);
        assert!(top(Rect { x: 0., y: 0., w: 221., h: 600. }).collapsed);
        for width in MIN_WIDTH as u32..=MAX_WIDTH as u32 {
            let t = top(Rect { x: 0., y: 0., w: width as f32, h: 600. });
            let drawn = if t.collapsed { vec![t.toggle, t.agents, t.more] } else { vec![t.toggle, t.agents, t.palette, t.new] };
            assert!(drawn.windows(2).all(|p| p[0].x + p[0].w <= p[1].x), "buttons overlap at width {width}: {drawn:?}");
        }
        let list = list_rect(bar());
        for width in [MIN_WIDTH, WIDTH] {
            let at = Rect { w: width, ..bar() };
            let f = foot(at, false);
            let (host, gear) = (f.add_host.unwrap(), f.settings.unwrap());
            assert!(f.filter.y >= list.y + list.h && gear.y + gear.h <= at.y + at.h, "the bottom row sits under the list");
            assert!(f.filter.x + f.filter.w < f.new_session.x && f.new_session.x < host.x && host.x < gear.x);
            let typing = foot(at, true);
            assert!(typing.filter.w > BUTTON && typing.filter.x + typing.filter.w < typing.new_session.x);
        }
    }

    #[test]
    fn the_filter_keeps_what_matches_and_opens_its_folds() {
        let section = |host: &str| Section { host: host.into(), here: false, sessions: vec![("brook".into(), vec!["zsh".into(), "wheel".into()])], collapsed: true, folded: vec!["brook".into()] };
        let cut = |q: &str| filtered(vec![section("Agent"), section("This Mac")], q, str::to_owned, |_, s| s.to_owned(), |_, t| t.to_owned());
        let host = cut("ag");
        assert_eq!((host.len(), host[0].host.as_str(), host[0].sessions[0].1.len(), host[0].collapsed, host[0].folded.len()), (1, "Agent", 2, false, 0));
        assert_eq!(cut("BROO")[1].sessions[0].1.len(), 2);
        assert_eq!(cut("whe")[0].sessions[0].1, vec!["wheel".to_owned()]);
        assert!(cut("nothing").is_empty());
        assert_eq!(match_range("Agent", "ag"), Some(0..2));
        assert_eq!(match_range("café wheel", "É W"), Some(3..7));
        assert_eq!(match_range("zsh", ""), None);
    }

    fn window(id: &str, x: f32, sidebar: bool) -> DropWindow {
        let frame = Rect { x, y: 0., w: 1200., h: 720. };
        let bar = Rect { x, y: 0., w: WIDTH, h: 600. };
        let placed = layout(&one_host(&ids(3)), bar, 0.);
        DropWindow { id: id.into(), frame, sidebar: sidebar.then_some(bar), rows: placed.rows.iter().map(|r| r.rect).collect(), lists: placed.lists, elsewhere: placed.elsewhere, list: list_rect(bar), little: false, spaces: ids(3), shown: Some("s1".into()), layers: vec![] }
    }

    #[test]
    fn a_space_lands_among_the_tabs_of_the_session_under_the_pointer() {
        let placed = two_sessions();
        let mut w = window("w1", 0., true);
        w.lists = placed.lists.clone();
        let at = |y: f32| space_target(20., y, &[w.clone()], None);
        let into = |session: &str, index: usize| SpaceDropTarget::Sidebar { window: "w1".into(), session: Some(session.into()), index };
        assert_eq!(at(placed.rows[0].rect.y + 2.), into("n1", 0));
        assert_eq!(at(placed.rows[1].rect.y + ROW_H - 2.), into("n1", 2));
        assert_eq!(at(placed.rows[2].rect.y + 2.), into("n2", 0));
        assert_eq!(at(540.), into("n2", 1));
        assert_eq!(bar_rect(&placed.lists[1], 0).unwrap().y, placed.rows[2].rect.y - 2.);
        assert_eq!(bar_rect(&placed.lists[1], 1).unwrap().y, placed.rows[2].rect.y + ROW_H);
    }

    #[test]
    fn another_hosts_tabs_take_no_drop() {
        let sections = [
            Section { host: "local".into(), here: true, sessions: vec![("n1".into(), ids(2))], collapsed: false, folded: vec![] },
            Section { host: "b".into(), here: false, sessions: vec![("n1".into(), vec!["r1".into()])], collapsed: false, folded: vec![] },
        ];
        let placed = layout(&sections, bar(), 0.);
        let mut w = window("w1", 0., true);
        (w.lists, w.rows, w.elsewhere) = (placed.lists.clone(), placed.rows.iter().map(|r| r.rect).collect(), placed.elsewhere.clone());
        let away = placed.away[0].rect;
        let all = [w];
        assert_eq!(space_target(20., away.y + 2., &all, None), SpaceDropTarget::Nothing);
        assert_eq!(pane_target(20., away.y + 2., &all, None, "p1", Some("s9")), PaneTarget::Nothing);
        // Under it, no session of this host is reached across it: the window's body takes the space.
        let below = placed.elsewhere[0];
        assert_eq!(space_target(20., below.y + below.h + 2., &all, None), SpaceDropTarget::Window("w1".into()));
    }

    #[test]
    fn new_session_shows_under_an_empty_host_and_a_folded_host_shows_its_heading_alone() {
        let host = |name: &str, sessions: Vec<(String, Vec<String>)>, collapsed| Section { host: name.into(), here: name == "local", sessions, collapsed, folded: vec![] };
        let sections = [
            host("local", vec![("n1".into(), ids(2))], false),
            host("empty", vec![], false),
            host("folded", vec![("a".into(), vec!["r1".into()])], true),
            host("folded-empty", vec![], true),
        ];
        let placed = layout(&sections, bar(), 0.);
        assert_eq!(placed.new_sessions.iter().map(|(h, _)| h.as_str()).collect::<Vec<_>>(), ["empty"]);
        let (empty, folded) = (placed.hosts[1].1, placed.hosts[2].1);
        assert_eq!(placed.new_sessions[0].1, Rect { x: PAD, y: empty.y + HOST_H, w: WIDTH - 2. * PAD, h: ROW_H });
        assert_eq!(folded.y, empty.y + HOST_H + ROW_H + ROW_GAP + GROUP_GAP);
        assert_eq!(placed.hosts[3].1.y, folded.y + HOST_H + GROUP_GAP);
        assert!(placed.away.is_empty() && placed.labels.iter().all(|l| l.host == "local"));
        assert_eq!(placed.content, placed.hosts[3].1.y + HOST_H - TOP_H);
        let [new, fold] = heading_buttons(empty);
        assert!(new.x + new.w <= fold.x && fold.x + fold.w <= empty.x + empty.w);
        assert!(new.y >= empty.y && new.y + new.h <= empty.y + empty.h);
    }

    #[test]
    fn a_folded_session_keeps_its_divider_and_drops_its_tabs() {
        let section = |folded: Vec<String>| Section { host: "local".into(), here: true, sessions: vec![("n1".into(), ids(2)), ("n2".into(), vec!["t1".into()])], collapsed: false, folded };
        let open = layout(&[section(vec![])], bar(), 0.);
        let shut = layout(&[section(vec!["n1".into()])], bar(), 0.);
        assert_eq!(shut.labels.len(), 2);
        assert_eq!(shut.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["t1"]);
        assert_eq!(open.content - shut.content, 2. * (ROW_H + ROW_GAP));
        assert_eq!(shut.labels[1].rect.y, shut.labels[0].rect.y + SESSION_H + 2. * SESSION_GAP);
        assert!(shut.lists[0].rows.is_empty());
        assert_eq!(session_fold_key("local", "n1"), "session:local:n1");
    }

    #[test]
    fn the_card_centres_on_the_pointer_and_the_chip_stays_on_its_screen() {
        assert_eq!(card_frame(1000., 500.), Rect { x: 885., y: 425., w: CARD_W, h: CARD_H });
        let screen = Rect { x: 0., y: 25., w: 1920., h: 1055. };
        assert_eq!(chip_origin(300., 400., (120., 24.), screen), (312., 412.));
        // At the right and bottom edges it stays inside the visible frame.
        assert_eq!(chip_origin(1900., 1070., (120., 24.), screen), (1800., 1056.));
        assert_eq!(chip_origin(-50., 0., (120., 24.), screen), (0., 25.));
    }

    #[test]
    fn the_front_window_under_the_pointer_takes_the_space() {
        let (front, back) = (window("w1", 0., true), window("w2", 600., true));
        let both = [front.clone(), back.clone()];
        assert_eq!(space_target(20., 400., &both, None), SpaceDropTarget::Sidebar { window: "w1".into(), session: Some("n1".into()), index: 3 });
        assert_eq!(space_target(20., 60., &both, None), SpaceDropTarget::Sidebar { window: "w1".into(), session: Some("n1".into()), index: 0 });
        assert_eq!(space_target(900., 400., &both, None), SpaceDropTarget::Window("w1".into()));
        // Past the front window's right edge the window behind it is under the pointer.
        assert_eq!(space_target(1500., 400., &both, None), SpaceDropTarget::Window("w2".into()));
        assert_eq!(space_target(620., 400., &[back.clone(), front], None), SpaceDropTarget::Sidebar { window: "w2".into(), session: Some("n1".into()), index: 3 });
        assert_eq!(space_target(1900., 400., &both, None), SpaceDropTarget::Desktop);
        assert_eq!(space_target(20., 400., &[window("w3", 0., false)], None), SpaceDropTarget::Window("w3".into()));
        assert_eq!(space_target(20., 400., &[], None), SpaceDropTarget::Desktop);
    }

    fn scrolled_window(spaces: usize, scroll: f32) -> (DropWindow, Layout) {
        let placed = layout(&one_host(&ids(spaces)), bar(), scroll);
        let w = DropWindow { id: "w1".into(), frame: Rect { x: 0., y: 0., w: 1200., h: 720. }, sidebar: Some(bar()), rows: placed.rows.iter().map(|r| r.rect).collect(), lists: placed.lists.clone(), elsewhere: vec![],
            list: list_rect(bar()), little: false, spaces: ids(spaces), shown: Some("s9".into()), layers: vec![] };
        (w, placed)
    }

    #[test]
    fn a_pane_released_over_a_tab_row_lands_in_that_space() {
        let (w, placed) = scrolled_window(3, 0.);
        let first = placed.rows[0].rect;
        for y in [first.y + 1., first.y + first.h - 1.] {
            assert_eq!(pane_target(20., y, &[w.clone()], None, "p1", Some("s3")), PaneTarget::Away(PaneAway::End("s1".into()), Some(("w1".into(), "s1".into()))), "y {y}");
        }
        // Its own space takes nothing; the empty room under the last tab is a new space.
        assert_eq!(pane_target(20., first.y + 5., std::slice::from_ref(&w), None, "p1", Some("s1")), PaneTarget::Nothing);
        assert_eq!(pane_target(20., 500., &[w], None, "p1", Some("s3")), PaneTarget::Away(PaneAway::NewSpace("w1".into()), None));
    }

    #[test]
    fn the_top_row_is_on_no_space() {
        let (w, placed) = scrolled_window(24, 100.);
        // The first tab is scrolled under the top row.
        assert!(placed.rows[0].rect.y < TOP_H);
        let top_y = placed.rows[0].rect.y + 2.;
        let all = [w];
        for y in [20., top_y.max(1.).min(TOP_H - 1.)] {
            assert_eq!(pane_target(20., y, &all, None, "p1", Some("s23")), PaneTarget::Nothing, "pane at y {y}");
            assert!(matches!(space_target(20., y, &all, None), SpaceDropTarget::Window(_)), "space at y {y}");
        }
        assert!(space_at(&placed.rows, bar(), 20., 20.).is_none());
        // In the list a drop counts only the rows above it: the ones scrolled out above all count.
        let hidden_above = placed.rows.iter().filter(|r| r.rect.y + r.rect.h <= TOP_H).count();
        assert!(hidden_above > 0);
        match space_target(20., TOP_H + 1., &all, None) {
            SpaceDropTarget::Sidebar { index, .. } => assert!(index >= hidden_above && index <= hidden_above + 1, "index {index} with {hidden_above} hidden above"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_popover_is_in_front_and_between_cards_the_nearer_one_counts() {
        let card = |session: &str, y: f32, n: usize| DropCard { session: session.into(), frame: Rect { x: 12., y, w: 296., h: 60. }, rows: (0..n).map(|i| Rect { x: 22., y: y + 35. + i as f32 * 24., w: 276., h: 24. }).collect(), spaces: (0..n).map(|i| format!("{session}-{i}")).collect() };
        let popover = DropPopover { frame: Rect { x: 0., y: 0., w: 320., h: 300. }, cards: vec![card("n1", 60., 2), card("n2", 140., 0)] };
        let w = [window("w1", 0., true)];
        assert_eq!(space_target(100., 110., &w, Some(&popover)), SpaceDropTarget::Card { session: "n1".into(), index: 1 });
        assert_eq!(space_target(100., 61., &w, Some(&popover)), SpaceDropTarget::Card { session: "n1".into(), index: 0 });
        assert_eq!(space_target(100., 135., &w, Some(&popover)), SpaceDropTarget::Card { session: "n2".into(), index: 0 });
        assert_eq!(space_target(100., 10., &w, Some(&popover)), SpaceDropTarget::Card { session: "n1".into(), index: 0 });
        assert_eq!(space_target(600., 100., &w, Some(&popover)), SpaceDropTarget::Window("w1".into()));
    }

    #[test]
    fn a_drop_into_another_list_or_its_own_sends_the_index_wheeld_counts() {
        let held = ids(3);
        // Into another session: the index as counted, the end as none.
        assert_eq!(drop_move(Some(2), &held, "x"), Some(Some(2)));
        assert_eq!(drop_move(None, &held, "x"), Some(None));
        // Within its own: past its slot counts it out; beside it or already last changes nothing.
        assert_eq!(drop_move(Some(3), &held, "s1"), Some(Some(2)));
        assert_eq!(drop_move(Some(0), &held, "s3"), Some(Some(0)));
        assert_eq!(drop_move(Some(1), &held, "s1"), None);
        assert_eq!(drop_move(Some(0), &held, "s1"), None);
        assert_eq!(drop_move(None, &held, "s3"), None);
        assert_eq!(drop_move(None, &held, "s1"), Some(None));
    }

    #[test]
    fn the_hint_names_what_releasing_does() {
        let (session, title) = (|s: &str| format!("S-{s}"), |w: &str| format!("T-{w}"));
        assert_eq!(space_hint(&SpaceDropTarget::Sidebar { window: "w".into(), session: None, index: 0 }, "x", session, title), "Place “x” here in “T-w”");
        assert_eq!(space_hint(&SpaceDropTarget::Window("w".into()), "x", session, title), "Move “x” to “T-w”");
        assert_eq!(space_hint(&SpaceDropTarget::Card { session: "n".into(), index: 0 }, "x", session, title), "Move “x” to the “S-n” session");
        assert_eq!(space_hint(&SpaceDropTarget::Desktop, "x", session, title), "Release to open “x” in a little window");
        assert_eq!(little_origin(1250., 300., (480., 330.)), (1010., 135.));
    }

    #[test]
    fn a_session_drops_only_in_its_own_hosts_block_and_the_end_bar_clears_its_tabs() {
        let section = |host: &str, here: bool| Section { host: host.into(), here, collapsed: false, folded: Default::default(), sessions: vec![("a".into(), vec!["t1".into()]), ("b".into(), vec!["t2".into()])] };
        let sidebar = Rect { x: 0., y: 0., w: 200., h: 900. };
        let placed = layout(&[section("here", true), section("far", false)], sidebar, 0.);
        let last = |host: &str| placed.rows.iter().chain(&placed.away).filter(|r| r.host == host).map(|r| r.rect.y + r.rect.h).fold(0., f32::max);
        assert_eq!(session_bar_rect(&placed, "here", 2).map(|r| r.y), Some(last("here")));
        assert_eq!(session_bar_rect(&placed, "far", 2).map(|r| r.y), Some(last("far")));
        let far = placed.hosts[1].1.y;
        assert_eq!(session_drop_index(&placed, sidebar, "far", 20., far + 1.), Some(0));
        assert_eq!(session_drop_index(&placed, sidebar, "here", 20., far + 1.), None);
        assert_eq!(session_drop_index(&placed, sidebar, "far", 20., far - 20.), None);
        assert_eq!(session_drop_index(&placed, sidebar, "far", 500., far + 1.), None);
    }

    #[test]
    fn the_bar_hides_beside_the_dragged_row_and_the_move_index_counts_it_out() {
        let held = ids(4);
        assert_eq!(bar_index(1, &held, "s2"), None);
        assert_eq!(bar_index(2, &held, "s2"), None);
        assert_eq!(bar_index(0, &held, "s2"), Some(0));
        let label = |session: &str, y: f32| Label { host: "h".into(), session: session.into(), rect: Rect { x: 0., y, w: 100., h: 20. } };
        let labels = [label("a", 0.), label("b", 100.), label("c", 200.)];
        assert_eq!(session_index_above(&labels, 5.), 0);
        assert_eq!(session_index_above(&labels, 115.), 2);
        assert_eq!(session_index_above(&labels, 400.), 3);
        assert_eq!(bar_index(4, &held, "s2"), Some(4));
        assert_eq!(move_index(4, &held, "s2"), 3);
        assert_eq!(move_index(0, &held, "s2"), 0);
        assert_eq!(move_index(1, &held, "s4"), 1);
    }

    #[test]
    fn a_pane_lands_on_a_row_a_strip_another_grid_or_the_desktop() {
        let mut w2 = window("w2", 1300., true);
        w2.shown = Some("s2".into());
        w2.layers = vec![DropLayer { card: None, panes: vec![("q1".into(), Rect { x: 1550., y: 40., w: 400., h: 600. })] }];
        let mut little = window("l1", 1500., false);
        little.little = true;
        little.frame = Rect { x: 1500., y: 500., w: 200., h: 100. };
        let row = rows(&ids(3), Rect { x: 1300., y: 0., w: WIDTH, h: 600. });
        let (rx, ry) = (row[0].rect.x + 20., row[0].rect.y + 5.);
        let all = [little, w2, window("w1", 0., true)];
        let away = |a: PaneAway, hold: Option<(&str, &str)>| PaneTarget::Away(a, hold.map(|(w, s)| (w.to_owned(), s.to_owned())));
        assert_eq!(pane_target(rx, ry, &all, None, "p1", Some("s3")), away(PaneAway::End("s1".into()), Some(("w2", "s1"))));
        assert_eq!(pane_target(rx, ry, &all, None, "p1", Some("s1")), PaneTarget::Nothing);
        assert_eq!(pane_target(1320., 500., &all, None, "p1", Some("s3")), away(PaneAway::NewSpace("w2".into()), None));
        assert_eq!(pane_target(1600., 300., &all, None, "p1", Some("s3")), away(PaneAway::Beside { pane: "q1".into(), dir: wheel_proto::Dir::Left, space: "s2".into() }, None));
        assert_eq!(pane_target(1600., 300., &all, None, "p1", Some("s2")), PaneTarget::Home("w2".into()));
        assert_eq!(pane_target(1600., 550., &all, None, "p1", Some("s3")), PaneTarget::Nothing);
        let mut own = all[0].clone();
        own.shown = Some("s9".into());
        assert_eq!(pane_target(1600., 550., &[own], None, "p1", Some("s9")), PaneTarget::Home("l1".into()));
        // Over a card, only a pane's edge zone docks.
        let mut carded = all[1].clone();
        carded.layers.push(DropLayer { card: Some(Rect { x: 1600., y: 100., w: 200., h: 200. }), panes: vec![("c1".into(), Rect { x: 1600., y: 100., w: 200., h: 200. })] });
        assert_eq!(pane_target(1700., 200., &[carded.clone()], None, "p1", Some("s3")), PaneTarget::Nothing);
        assert_eq!(pane_target(1610., 200., &[carded], None, "p1", Some("s3")), away(PaneAway::Beside { pane: "c1".into(), dir: wheel_proto::Dir::Left, space: "s2".into() }, None));
        assert_eq!(pane_target(2600., 300., &all, None, "p1", Some("s3")), away(PaneAway::Desktop, None));
        assert_eq!(pane_hint(&PaneAway::End("s1".into()), "Terminal", |_| Some("wheel".into()), |_| "W".into()), "Move “Terminal” to the end of “wheel”");
        assert_eq!(pane_hint(&PaneAway::NewSpace("w2".into()), "Terminal", |_| None, |_| "W".into()), "Move “Terminal” into a new space in “W”");
    }

    #[test]
    fn a_space_menu_moves_to_another_session_through_one_submenu() {
        let sessions = vec![("n1".to_owned(), "Main".to_owned()), ("n2".to_owned(), "Other".to_owned())];
        let items = menu(Some("n1"), &sessions, &ids(3), false);
        assert_eq!(crate::menu::lines(&items), ["Rename Space…", "New Pane", "-", "Move to Session ▸", "Open in Little Window", "-", "Close Other Spaces…", "Close Space"]);
        // The space's own session is left out; New Session follows a divider.
        assert_eq!(crate::menu::lines(&items[2].children), ["Other", "-", "New Session"]);
        assert_eq!(items[2].children.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["session:n2", "new-session"]);
        assert_eq!(menu(Some("n1"), &sessions, &ids(3), true)[3].title, "Go to Little Window");
        assert!(items[4..].iter().all(|i| i.destructive && i.enabled));
        // A session's only space has no others to close.
        assert_eq!(menu(Some("n1"), &sessions, &ids(1), false).iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["rename", "new-pane", "move", "little", "close"]);
    }

    #[test]
    fn a_rename_is_checked_before_it_is_sent() {
        assert_eq!(rename_check("  ", true, false), Err("A space needs a name.".into()));
        assert_eq!(rename_check("x", false, false), Err("Not connected to wheeld.".into()));
        assert_eq!(rename_check("  wheel ", true, false), Ok("wheel".into()));
        // An empty pane name clears it.
        assert_eq!(rename_check("  ", true, true), Ok(String::new()));
    }

    #[test]
    fn a_heading_marks_each_link_state() {
        let mark = |up, restarting, failed, behind, update| HostMark::of(false, up, restarting, failed, behind, update);
        assert_eq!(mark(true, false, false, None, false), None);
        assert_eq!(mark(true, false, false, None, true), Some(HostMark::Update));
        assert_eq!(mark(false, false, false, None, false), Some(HostMark::Connecting));
        assert_eq!(mark(false, false, true, None, true), Some(HostMark::Unreachable));
        assert_eq!(mark(false, true, true, None, false), Some(HostMark::Restarting));
        assert_eq!(mark(false, false, false, Some((13, 14)), false), Some(HostMark::OtherLevel { older: true }));
        assert_eq!(mark(false, false, false, Some((15, 14)), true), Some(HostMark::OtherLevel { older: false }));
        assert_eq!(HostMark::of(true, false, false, false, Some((13, 14)), false), Some(HostMark::MustUpdate));
        assert_eq!(HostMark::of(true, false, false, false, Some((15, 14)), false), Some(HostMark::OtherLevel { older: false }));
    }
}
