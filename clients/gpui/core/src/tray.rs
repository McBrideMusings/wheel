//! A space's tray: the chip over its grid while it has backgrounded panes, and the list the chip
//! opens (TrayChip.swift `TrayPlace`, `TrayChip`, `TrayList`; AppModel.swift `trayTitle`). Where
//! the chip sits is this client's own (ADR-0022): one place for every space, never sent to wheeld.
use crate::layout::{Leaf, Rect};
use wheel_proto::Dir;

/// The chip's side and its gap from the grid's edges, as the Swift client's.
pub const SIZE: f32 = 34.;
pub const MARGIN: f32 = 8.;
/// A list row's height, the list's padding above and below its rows, and its width.
pub const ROW: f32 = 30.;
pub const PAD: f32 = 6.;
pub const LIST_W: f32 = 240.;
/// The gap between the chip and its list.
pub const GAP: f32 = 6.;
/// A row's pop-out button: its side and its inset from the row's right edge.
pub const POP: f32 = 22.;
pub const POP_INSET: f32 = 12.;
/// How far a press on the chip goes before it drags the chip instead of clicking it.
pub const DRAG_DISTANCE: f32 = 6.;

/// The point along an edge the chip keeps its distance from: the window's start (left or top),
/// its middle, or its end (right or bottom). Measured on the window, not the grid, so a sidebar
/// that opens or closes moves the chip only when the grid's edge reaches it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Anchor {
    Start,
    Middle,
    End,
}

const ANCHORS: [(Anchor, &str); 3] = [(Anchor::Start, "start"), (Anchor::Middle, "middle"), (Anchor::End, "end")];

/// Which edge of the grid the chip is pinned to, and where along it: `offset` points from its
/// anchor to the chip's centre (towards the window's middle from Start or End, rightward or
/// downward from Middle). A resize keeps that distance, clamped to fit the grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub edge: Dir,
    pub anchor: Anchor,
    pub offset: f32,
}

/// Half way down the right edge, where the chip has always started.
impl Default for Place {
    fn default() -> Self {
        Self { edge: Dir::Right, anchor: Anchor::Middle, offset: 0. }
    }
}

pub fn anchor_name(anchor: Anchor) -> &'static str {
    ANCHORS.iter().find(|a| a.0 == anchor).map_or("middle", |a| a.1)
}

pub fn edge_name(edge: Dir) -> &'static str {
    match edge {
        Dir::Left => "left",
        Dir::Right => "right",
        Dir::Up => "up",
        Dir::Down => "down",
    }
}

impl Place {
    /// A place in this client's text form, `<edge>:<anchor>:<offset>`; None for anything else.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.trim().split(':');
        let (edge, anchor, offset) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        let edge = [Dir::Left, Dir::Right, Dir::Up, Dir::Down].into_iter().find(|d| edge_name(*d) == edge)?;
        let anchor = ANCHORS.iter().find(|a| a.1 == anchor)?.0;
        let offset: f32 = offset.parse().ok().filter(|o: &f32| o.is_finite())?;
        Some(Self { edge, anchor, offset })
    }
    pub fn text(&self) -> String {
        format!("{}:{}:{}", edge_name(self.edge), anchor_name(self.anchor), self.offset)
    }
    /// The chip's top left corner (window coordinates) on `grid`, in a window `window` wide and high.
    pub fn origin(&self, grid: Rect, window: (f32, f32)) -> (f32, f32) {
        let side = matches!(self.edge, Dir::Left | Dir::Right);
        let (span, lo, len) = if side { (window.1, grid.y, grid.h) } else { (window.0, grid.x, grid.w) };
        let centre = match self.anchor {
            Anchor::Start => self.offset,
            Anchor::Middle => span / 2. + self.offset,
            Anchor::End => span - self.offset,
        };
        // The chip stays inside the grid's margin; a grid too small for it starts at the margin.
        let first = lo + MARGIN;
        let along = (centre - SIZE / 2.).min(lo + len - MARGIN - SIZE).max(first);
        match self.edge {
            Dir::Left => (grid.x + MARGIN, along),
            Dir::Right => (grid.x + grid.w - SIZE - MARGIN, along),
            Dir::Up => (along, grid.y + MARGIN),
            Dir::Down => (along, grid.y + grid.h - SIZE - MARGIN),
        }
    }
    /// The place a drop at (`x`, `y`) (window coordinates) makes: the grid's edge nearest it, and
    /// its distance along that edge from the nearest of the window's start, middle and end.
    pub fn nearest(x: f32, y: f32, grid: Rect, window: (f32, f32)) -> Self {
        let (gx, gy) = (x - grid.x, y - grid.y);
        let gaps = [(Dir::Left, gx), (Dir::Right, grid.w - gx), (Dir::Up, gy), (Dir::Down, grid.h - gy)];
        let edge = gaps.iter().fold(gaps[0], |best, g| if g.1 < best.1 { *g } else { best }).0;
        let side = matches!(edge, Dir::Left | Dir::Right);
        // The drop puts the chip's centre where the pointer let go, as far as the grid allows.
        let span = if side { window.1 } else { window.0 };
        let dropped = Self { edge, anchor: Anchor::Start, offset: if side { y } else { x } };
        let (ox, oy) = dropped.origin(grid, window);
        let centre = if side { oy } else { ox } + SIZE / 2.;
        let (anchor, offset) = [(Anchor::Start, centre), (Anchor::Middle, centre - span / 2.), (Anchor::End, span - centre)]
            .into_iter().fold((Anchor::Start, centre), |best, a| if a.1.abs() < best.1.abs() { a } else { best });
        Self { edge, anchor, offset }
    }
}

/// Where the list of `rows` rows opens beside a chip at `chip`, on the side away from the edge
/// the chip is pinned to, kept inside `area` (window coordinates).
pub fn list_rect(chip: Rect, edge: Dir, rows: usize, area: Rect) -> Rect {
    let (w, h) = (LIST_W, rows as f32 * ROW + 2. * PAD);
    let (cx, cy) = (chip.x + chip.w / 2., chip.y + chip.h / 2.);
    let (x, y) = match edge {
        Dir::Right => (chip.x - GAP - w, cy - h / 2.),
        Dir::Left => (chip.x + chip.w + GAP, cy - h / 2.),
        Dir::Up => (cx - w / 2., chip.y + chip.h + GAP),
        Dir::Down => (cx - w / 2., chip.y - GAP - h),
    };
    let clamp = |v: f32, lo: f32, size: f32, room: f32| v.min(lo + room - size).max(lo);
    Rect { x: clamp(x, area.x, w, area.w), y: clamp(y, area.y, h, area.h), w, h }
}

/// What every list and title calls a pane whose type is not chosen yet.
pub const NEW_PANE: &str = "New pane";

/// The width a row's name has: the list less its border, the row's left padding, the tile, the
/// gaps either side of the name and the pop-out button with its inset.
pub const NAME_W: f32 = LIST_W - 2. - 12. - TILE - 8. - 8. - POP - POP_INSET;
/// A row's pane tile.
pub const TILE: f32 = 18.;
/// How fast a name too long for its room scrolls, in points a second.
const MARQUEE_SPEED: f32 = 40.;

/// How far left a name `overflow` points too wide is shifted at `t` (0 to 1) through one cycle of
/// its marquee: held at the start, scrolled to its end, held there, then scrolled back.
pub fn marquee_offset(t: f32, overflow: f32) -> f32 {
    let t = t.rem_euclid(1.);
    let along = match t {
        t if t < 0.2 => 0.,
        t if t < 0.6 => (t - 0.2) / 0.4,
        t if t < 0.8 => 1.,
        t => 1. - (t - 0.8) / 0.2,
    };
    overflow.max(0.) * along
}

/// How long one marquee cycle of a name `overflow` points too wide lasts, in milliseconds.
pub fn marquee_cycle_ms(overflow: f32) -> u64 {
    ((overflow.max(0.) / MARQUEE_SPEED / 0.4 * 1000.) as u64).max(3000)
}

/// The name a tray row shows for a pane: the name a person or an agent gave it, else the title its
/// program set, else its agent or page, never a status.
pub fn title(leaf: &Leaf) -> String {
    if let Some(named) = leaf.name.as_deref().or(leaf.title.as_deref()).map(str::trim).filter(|n| !n.is_empty()) {
        return named.to_owned();
    }
    match leaf.kind.as_str() {
        "empty" => NEW_PANE.into(),
        "terminal" => leaf.harness.as_deref().map_or_else(|| "Terminal".into(), crate::settings::agent_title),
        "web" | "plugin" => leaf.label.clone(),
        "browser" => {
            let url = leaf.url.as_deref().unwrap_or(&leaf.label);
            url.split_once("://").map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default())
                .map(|host| host.rsplit_once('@').map_or(host, |(_, h)| h))
                .map(|host| host.split(':').next().unwrap_or(host))
                .filter(|host| !host.is_empty()).unwrap_or(url).to_owned()
        }
        "agent" => crate::settings::agent_title(leaf.harness.as_deref().unwrap_or("agent")),
        _ => "Pane".into(),
    }
}

/// The SF Symbol a tray row draws for a pane's kind (SpacesView.swift `PaneKind.icon`).
pub fn icon(kind: &str) -> &'static str {
    match kind {
        "empty" => "rectangle.dashed",
        "terminal" => "terminal",
        "web" | "plugin" => "doc.text",
        "browser" => "safari",
        "agent" => "bubble.left.and.text.bubble.right",
        _ => "questionmark.square.dashed",
    }
}

impl crate::prefs::Pref for Place {
    const FILE: &'static str = "tray-place";
    const WHAT: &'static str = "tray chip's place";
    fn parse(text: &str) -> Option<Self> {
        Place::parse(text)
    }
    fn text(&self) -> String {
        Place::text(self)
    }
}

pub type Store = crate::prefs::Store<Place>;

/// A press on the chip: where it went down and where the pointer is; `moved` once it went
/// `DRAG_DISTANCE`, after which the release places the chip instead of opening the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Drag {
    pub start: (f32, f32),
    pub at: (f32, f32),
    pub moved: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(kind: &str) -> Leaf {
        Leaf { id: "p".into(), kind: kind.into(), label: String::new(), term: None, url: None, scope: None, agent: None, harness: None, name: None, title: None, status: None, visited: vec![], mirror: None, quiet: false, pinned: false, program: None, files: None, page: None }
    }

    const WINDOW: (f32, f32) = (1016., 676.);
    /// The grid in a 1016 by 676 window: 40 under the title row, 36 over the bottom row, 8 in from
    /// the sides; with the sidebar open its left edge moves to 236.
    const GRID: Rect = Rect { x: 8., y: 40., w: 1000., h: 600. };
    const WITH_SIDEBAR: Rect = Rect { x: 236., y: 40., w: 772., h: 600. };
    fn place(edge: Dir, anchor: Anchor, offset: f32) -> Place {
        Place { edge, anchor, offset }
    }

    #[test]
    fn a_row_shows_the_pane_name_then_its_title_then_its_kind() {
        let mut l = leaf("terminal");
        assert_eq!(title(&l), "Terminal");
        l.title = Some("vim notes.md".into());
        assert_eq!(title(&l), "vim notes.md");
        l.name = Some("Notes".into());
        assert_eq!(title(&l), "Notes");
    }

    #[test]
    fn a_long_name_holds_scrolls_holds_and_comes_back() {
        assert_eq!(marquee_offset(0.1, 100.), 0.);
        for (t, want) in [(0.4, 50.), (0.7, 100.), (0.9, 50.)] {
            assert!((marquee_offset(t, 100.) - want).abs() < 0.01, "t {t}");
        }
        assert_eq!(marquee_offset(0.5, -5.), 0.);
    }

    #[test]
    fn a_place_reads_back_its_edge_anchor_and_offset() {
        assert_eq!(Place::parse("left:start:120"), Some(place(Dir::Left, Anchor::Start, 120.)));
        assert_eq!(Place::parse("down:middle:-40.5"), Some(place(Dir::Down, Anchor::Middle, -40.5)));
        assert_eq!(Place::parse("right:0.5"), None);
        assert_eq!(Place::parse("up:centre:0"), None);
        assert_eq!(Place::parse("up:end:NaN"), None);
        assert_eq!(Place::parse("up:end:3:4"), None);
        let p = place(Dir::Up, Anchor::End, 75.25);
        assert_eq!(Place::parse(&p.text()), Some(p));
    }

    #[test]
    fn the_chip_sits_half_way_down_the_right_edge_by_default() {
        let (x, y) = Place::default().origin(GRID, WINDOW);
        assert_eq!((x, y + SIZE / 2.), (8. + 1000. - SIZE - MARGIN, 338.));
        assert_eq!(place(Dir::Left, Anchor::Start, 0.).origin(GRID, WINDOW), (16., 48.));
        assert_eq!(place(Dir::Right, Anchor::End, 0.).origin(GRID, WINDOW), (966., 598.));
    }

    #[test]
    fn a_resize_keeps_the_chip_its_distance_from_its_anchor() {
        let bigger = (1416., 876.);
        let grid = Rect { x: 8., y: 40., w: 1400., h: 800. };
        // From the end: the same distance from the window's right edge.
        let end = place(Dir::Down, Anchor::End, 100.);
        assert_eq!(WINDOW.0 - end.origin(GRID, WINDOW).0, bigger.0 - end.origin(grid, bigger).0);
        // From the start: the same distance from the top, on the right edge.
        let start = place(Dir::Right, Anchor::Start, 200.);
        assert_eq!(start.origin(GRID, WINDOW).1, start.origin(grid, bigger).1);
        // From the middle: the same distance from the middle.
        let mid = place(Dir::Up, Anchor::Middle, -60.);
        assert_eq!(mid.origin(GRID, WINDOW).0 - WINDOW.0 / 2., mid.origin(grid, bigger).0 - bigger.0 / 2.);
        // A window too small for the distance keeps the chip inside the grid's margin.
        let small = Rect { x: 8., y: 40., w: 200., h: 600. };
        assert_eq!(place(Dir::Down, Anchor::End, 300.).origin(small, (216., 676.)).0, 8. + MARGIN);
    }

    #[test]
    fn the_sidebar_moves_the_chip_only_where_the_grid_edge_reaches_it() {
        for p in [Place::default(), place(Dir::Down, Anchor::End, 100.), place(Dir::Up, Anchor::Start, 400.), place(Dir::Right, Anchor::Middle, 30.)] {
            assert_eq!(p.origin(GRID, WINDOW), p.origin(WITH_SIDEBAR, WINDOW), "{p:?}");
        }
        // A chip near the left is held inside the grid while the sidebar is open, and comes back.
        let left = place(Dir::Down, Anchor::Start, 60.);
        assert_eq!(left.origin(WITH_SIDEBAR, WINDOW).0, 236. + MARGIN);
        assert_eq!(left.origin(GRID, WINDOW).0, 60. - SIZE / 2.);
    }

    #[test]
    fn a_drop_picks_the_nearest_edge_and_anchor() {
        assert_eq!(Place::nearest(1000., 340., GRID, WINDOW), place(Dir::Right, Anchor::Middle, 2.));
        assert_eq!(Place::nearest(900., 630., GRID, WINDOW), place(Dir::Down, Anchor::End, 116.));
        assert_eq!(Place::nearest(150., 50., GRID, WINDOW), place(Dir::Up, Anchor::Start, 150.));
        // A drop in a corner holds the chip inside the margin, measured from that corner.
        assert_eq!(Place::nearest(0., 0., GRID, WINDOW), place(Dir::Up, Anchor::Start, 8. + MARGIN + SIZE / 2.));
        // The chip's centre lands where the pointer let go.
        let p = Place::nearest(600., 45., GRID, WINDOW);
        assert_eq!(p.origin(GRID, WINDOW).0 + SIZE / 2., 600.);
    }

    #[test]
    fn the_list_opens_away_from_the_edge_and_stays_in_the_grid() {
        let area = Rect { x: 0., y: 40., w: 1000., h: 600. };
        let chip = Rect { x: 958., y: 323., w: SIZE, h: SIZE };
        let list = list_rect(chip, Dir::Right, 2, area);
        assert_eq!((list.x, list.w, list.h), (958. - GAP - LIST_W, LIST_W, 2. * ROW + 2. * PAD));
        let top = Rect { x: 8., y: 48., w: SIZE, h: SIZE };
        let below = list_rect(top, Dir::Up, 1, area);
        assert_eq!((below.x, below.y), (0., 48. + SIZE + GAP));
    }

    #[test]
    fn a_row_names_the_agent_or_the_page() {
        assert_eq!(title(&leaf("terminal")), "Terminal");
        assert_eq!(title(&Leaf { harness: Some("codex".into()), ..leaf("terminal") }), "Codex");
        assert_eq!(title(&Leaf { harness: Some("claude".into()), ..leaf("agent") }), "Claude");
        assert_eq!(title(&Leaf { label: "notes".into(), ..leaf("web") }), "notes");
        assert_eq!(title(&Leaf { url: Some("https://user@example.com:8080/a?b".into()), ..leaf("browser") }), "example.com");
        assert_eq!(title(&Leaf { url: Some("about:blank".into()), ..leaf("browser") }), "about:blank");
        assert_eq!(title(&leaf("empty")), NEW_PANE);
        assert_eq!(title(&leaf("gizmo")), "Pane");
    }
}
