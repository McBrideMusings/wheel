//! The window's title row (ADR-0061), drawn under a transparent title bar as Rex draws its header.
//! In Spaces mode it holds the traffic lights, the sidebar button, the session pill (the host's mark, the
//! session's name, the host under it), a tab per space of the session (a tile per pane, then the
//! space's name), and at the right end glyph buttons: +, the pinned views, More and ⌘ (ADR-0064).
//! In Agents and every plugin view it holds only the lights, the view buttons and ⌘, each where
//! Spaces mode puts it. A window too narrow for the pins holds one view button in More's slot.
//! While the sidebar shows it holds nothing, as Rex's does: the sidebar lists the spaces and the grid rises to the window's top.
//! Every control holds a fixed size and place, so a state change moves no neighbour.
use crate::layout::{Leaf, Rect};
use crate::tab_icons::{self, Glyph};

/// The row's height, the same in every mode so the grid never moves when the mode changes.
pub const HEIGHT: f32 = 40.0;
/// The width the traffic lights take at the left end, and where AppKit places the first light:
/// 12 pt in, centred on the row (the window's compact toolbar and `customTitlebarHeight` decide it).
pub const LIGHTS_W: f32 = 80.0;
pub const LIGHTS_X: f32 = 12.0;
/// Where the sidebar button's left edge is: after the traffic lights.
pub fn toggle_x() -> f32 {
    LIGHTS_W + 8.
}
/// A button's slot (minWidth 28, minHeight 26).
pub const BUTTON_W: f32 = 28.0;
pub const BUTTON_H: f32 = 26.0;
pub const BUTTON_Y: f32 = (HEIGHT - BUTTON_H) / 2.0;
/// The padding at the row's right end.
pub const TRAILING: f32 = 10.0;
/// The grid's and the sidebar's inset from the window's left edge.
pub const MARGIN: f32 = 10.0;

/// The Spaces and Agents row (Rex's header): the session pill 30 pt tall at a fixed width, cutting
/// its text at the end, then the tabs, and glyph buttons 28 pt square, 6 pt apart, 10 pt from the
/// right edge.
pub const PILL_H: f32 = 30.0;
pub const PILL_Y: f32 = (HEIGHT - PILL_H) / 2.0;
pub const PILL_GAP: f32 = 10.0;
pub const HOST_W: f32 = 150.0;
/// A space's tab: 240 pt wide while every tab fits, narrower down to 100 pt when they do not, 30 pt
/// tall, 4 pt apart; the tabs that still do not fit are left out, never the shown one.
pub const TAB_W: f32 = 240.0;
pub const TAB_MIN_W: f32 = 100.0;
pub const TAB_H: f32 = 30.0;
pub const TAB_Y: f32 = (HEIGHT - TAB_H) / 2.0;
pub const TAB_GAP: f32 = 4.0;
/// A tab's pane tiles: up to three, 18 pt, each 12 pt right of the one before.
pub const TILE: f32 = 18.0;
pub const TILE_STEP: f32 = 12.0;
pub const TILES_MAX: usize = 3;
/// A tab's close button, at its right end; its room is held whether or not it shows.
pub const TAB_CLOSE: f32 = 18.0;
/// Where `tab`'s close button is.
pub fn tab_close(tab: Rect) -> Rect {
    Rect { x: tab.x + tab.w - 6. - TAB_CLOSE, y: tab.y + (tab.h - TAB_CLOSE) / 2., w: TAB_CLOSE, h: TAB_CLOSE }
}
pub const GLYPH: f32 = 28.0;
pub const GLYPH_Y: f32 = (HEIGHT - GLYPH) / 2.0;
pub const GLYPH_GAP: f32 = 6.0;
pub const GLYPH_TRAILING: f32 = 10.0;

/// The words a new session's name is made from (WheelKit `SessionNames`).
const ADJECTIVES: [&str; 25] = ["bold", "brisk", "calm", "clear", "cool", "crisp", "dusky", "eager", "faint", "gentle", "golden", "hazy", "hushed", "keen", "lucid", "mellow", "misty", "quiet", "rapid", "silver", "steady", "swift", "tidal", "warm", "wild"];
const NOUNS: [&str; 25] = ["basin", "birch", "brook", "canyon", "cedar", "cove", "delta", "dune", "fjord", "glade", "harbor", "heath", "island", "lagoon", "meadow", "mesa", "ridge", "river", "shoal", "summit", "thicket", "tundra", "valley", "willow", "grove"];

/// A session name not in `taken`, `<adjective>-<noun>` picked at random as `SessionNames.next`
/// does; a number is added only when every pair is used.
pub fn session_name(taken: &[&str]) -> String {
    let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut pairs: Vec<String> = ADJECTIVES.iter().flat_map(|a| NOUNS.iter().map(move |n| format!("{a}-{n}"))).collect();
    for i in (1..pairs.len()).rev() {
        pairs.swap(i, (next() % (i as u64 + 1)) as usize);
    }
    if let Some(free) = pairs.iter().find(|p| !taken.contains(&p.as_str())) {
        return free.clone();
    }
    (2..).map(|n| format!("{}-{n}", pairs[0])).find(|p| !taken.contains(&p.as_str())).unwrap()
}

/// The modes a window's body draws (`WindowMode`), with the title and icon the menu shows.
pub const MODES: [(&str, &str, &str); 1] = [("spaces", "Spaces", "square.grid.2x2")];

/// What a pane's tile draws: its program's mark on the program's colour (Rex's tab glyphs), else
/// the browser's or terminal's tile or a lettermark for its kind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tile {
    Glyph(&'static Glyph),
    Letters(&'static str),
}

impl Tile {
    /// The catalogue id of the glyph, or the lettermark.
    pub fn name(self) -> &'static str {
        match self {
            Tile::Glyph(g) => g.id,
            Tile::Letters(l) => l,
        }
    }
}

/// A pane's tile: the agent's harness, else the program holding a terminal's foreground, else
/// the pane's kind.
pub fn tile(leaf: &Leaf) -> Tile {
    leaf.program
        .as_ref()
        .filter(|_| leaf.kind == "terminal" && leaf.harness.as_deref().and_then(tab_icons::for_harness).is_none())
        .and_then(tab_icons::for_program)
        .map_or_else(|| kind_tile(&leaf.kind, leaf.harness.as_deref()), Tile::Glyph)
}

const SETTINGS: &Glyph = tab_icons::own("settings");
const BROWSER: &Glyph = tab_icons::own("browser");
const TERMINAL: &Glyph = tab_icons::own("terminal");
pub const EMPTY: &Glyph = tab_icons::own("empty");

/// The tile of `kind` with no program to name: the harness's mark, else the browser's tile or
/// the kind's lettermark, else the new pane's tile or (a terminal) the terminal's.
pub fn kind_tile(kind: &str, harness: Option<&str>) -> Tile {
    if let Some(glyph) = harness.and_then(tab_icons::for_harness) {
        return Tile::Glyph(glyph);
    }
    Tile::Letters(match kind {
        "agent" => "AI",
        "web" => "≡",
        "plugin" => "◇",
        "files" => "F",
        "settings" => return Tile::Glyph(SETTINGS),
        "browser" => return Tile::Glyph(BROWSER),
        "empty" => return Tile::Glyph(EMPTY),
        _ => return Tile::Glyph(TERMINAL),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    /// The session pill: the host's mark, the session and the host; a press opens the switcher.
    Host,
    /// A space's tab, by the space's id; a press shows the space.
    Tab(String),
    /// A view's button, by its mode id: a press shows the view, or Spaces again while it shows.
    View(String),
    /// More: a press opens the list of Spaces and every view.
    Mode,
    /// The 11 pt arrow on the corner of a lit button in More's slot; a press opens the list.
    ModeArrow,
    Sidebar,
    SessionMenu,
    /// A `[[title.button]]` entry, by id.
    Plugin(String),
    /// The window's title.
    Title,
    Processes,
    Palette,
    /// The agent list's button; a press opens the list under it.
    Agents,
    Pin,
    NewSpace,
    /// The settings gear; a press opens Settings.
    Settings,
}

/// One thing drawn in the row: a pill, a button in its slot, or the title.
#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    pub hit: Hit,
    pub rect: Rect,
    /// A pill's or the title's text, a button's tooltip.
    pub label: String,
    /// The line under the session pill's name: the host.
    pub detail: String,
    /// The shown view's button; the pin while it is on; the shown space's tab.
    pub active: bool,
    /// The SF Symbol a button or the session pill draws; empty for ⌘K, the title and a tab.
    pub icon: String,
    /// A tab's pane tiles, in the space's order.
    pub marks: Vec<Tile>,
    pub badge: Option<String>,
    pub tint: Option<String>,
    /// A badge's dot, in `tint` when it names a colour, else needs-you orange.
    pub dot: bool,
    /// The speaker between the icon and the name.
    pub sound: bool,
    pub enabled: bool,
    /// Whether a press does anything: an entry with no command is an indicator.
    pub pressable: bool,
}

/// The row as laid out for one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub chips: Vec<Chip>,
}

/// The id a chip's frame is recorded under (`GET /geometry` `title_buttons`).
pub fn frame_id(hit: &Hit) -> Option<String> {
    Some(match hit {
        Hit::Host => "host".into(),
        Hit::Tab(id) => format!("tab-{id}"),
        Hit::View(mode) => format!("view-{mode}"),
        Hit::ModeArrow => "more-arrow".into(),
        Hit::Sidebar => "sidebar".into(),
        Hit::SessionMenu => "session".into(),
        Hit::Mode => "more".into(),
        Hit::Plugin(id) => format!("plugin-{id}"),
        Hit::Processes => "processes".into(),
        Hit::Palette => "palette".into(),
        Hit::Agents => "agents".into(),
        Hit::Pin => "pin".into(),
        Hit::NewSpace => "new-space".into(),
        Hit::Settings => "settings".into(),
        Hit::Title => return None,
    })
}

/// The session button's width while it carries a server's mark and the session's name.
pub const SESSION_W: f32 = 132.;

/// One space's tab: its id, its name, the tile of each pane that holds something, and whether
/// the window shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tab {
    pub id: String,
    pub name: String,
    pub marks: Vec<Tile>,
    pub shown: bool,
    /// One of its panes makes sound where it is not shown.
    pub sound: bool,
}

/// What the row shows: the session and its host, the session's spaces, the mode.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub session: String,
    pub host: String,
    /// The host's SF Symbol: a Mac or a rack.
    pub host_icon: String,
    /// A space with no tab here makes sound: the session pill says so.
    pub sound: bool,
    pub tabs: Vec<Tab>,
    /// The pinned views the shown space offers, in pin order, at most the pin count.
    pub pins: Vec<ViewButton>,
    /// The view the window shows; None in Spaces.
    pub active: Option<ViewButton>,
    /// The badge More carries: every offered view's that is neither pinned nor shown.
    pub more: Badge,
    /// The sidebar shows: it lists the spaces and holds the view list button, ⌘ and +, so the row holds nothing. Spaces mode only.
    pub sidebar: bool,
    /// Agents on every connected wheeld that wait on the person: the Agents button's count.
    pub waiting: usize,
}

/// One view's button: its mode id, title, SF Symbol and badge.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewButton {
    pub mode: String,
    pub title: String,
    pub icon: String,
    pub badge: Badge,
}

/// A view's badge as its feed's value says (`dot`, `count`, `tint`, ADR-0064).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Badge {
    pub dot: bool,
    pub count: Option<u64>,
    pub tint: Option<String>,
}

impl Badge {
    /// The badge a feed value describes; nothing for anything but an object.
    pub fn of(value: &serde_json::Value) -> Self {
        let count = value.get("count").and_then(serde_json::Value::as_u64).filter(|n| *n > 0);
        Badge {
            dot: value.get("dot").and_then(serde_json::Value::as_bool).unwrap_or(false) || count.is_some(),
            count,
            tint: value.get("tint").and_then(serde_json::Value::as_str).map(str::to_owned),
        }
    }
    pub fn shows(&self) -> bool {
        self.dot || self.count.is_some()
    }
    /// One badge standing for several: a dot, in the first tint, when any shows.
    pub fn any<'a>(badges: impl IntoIterator<Item = &'a Badge>) -> Badge {
        let showing: Vec<&Badge> = badges.into_iter().filter(|b| b.shows()).collect();
        Badge { dot: !showing.is_empty(), count: None, tint: showing.iter().find_map(|b| b.tint.clone()) }
    }
    fn put_on(&self, chip: &mut Chip) {
        chip.dot = self.shows();
        chip.badge = self.count.map(|n| if n > 99 { "99+".to_owned() } else { n.to_string() });
        chip.tint = self.tint.clone();
    }
}

/// The SF Symbol the Agents button draws.
pub const AGENTS_ICON: &str = "bubble.left.and.bubble.right";
/// The SF Symbol the one view button draws in Spaces when the window is too narrow for the pins.
pub const VIEWS_ICON: &str = "square.grid.2x2";
/// The corner arrow on a lit button in More's slot.
pub const ARROW: f32 = 11.0;

/// The arrow on the corner of More's slot `slot`.
pub fn arrow(slot: Rect) -> Rect {
    Rect { x: slot.x + slot.w - ARROW, y: slot.y + slot.h - ARROW, w: ARROW, h: ARROW }
}

fn chip(hit: Hit, rect: Rect, label: &str, icon: &str) -> Chip {
    Chip { hit, rect, label: label.to_owned(), detail: String::new(), active: false, icon: icon.to_owned(), marks: vec![], badge: None, tint: None, dot: false, sound: false, enabled: true, pressable: true }
}

/// The row for a window `width` points wide; empty while the sidebar shows.
pub fn row(width: f32, shown: &Shown) -> Row {
    if shown.sidebar {
        return Row { chips: vec![] };
    }
    // Slot 0 is ⌘, as every view's row has it; Settings takes the slot at the window's edge, one before it.
    let glyph = |i: f32| Rect { x: width - GLYPH_TRAILING - GLYPH - (i + 1.) * (GLYPH + GLYPH_GAP), y: GLYPH_Y, w: GLYPH, h: GLYPH };
    // The sidebar button sits where the sidebar's own toggle does, so it never moves as the sidebar opens.
    let toggle = Rect { x: toggle_x(), y: GLYPH_Y, w: GLYPH, h: GLYPH };
    let host_x = toggle.x + GLYPH + GLYPH_GAP;
    let tabs_x = host_x + HOST_W + PILL_GAP;
    // Too narrow when the pins and + leave the tabs less than one narrowest tab, whatever the mode,
    // so every slot keeps its place as the mode changes.
    let n = shown.pins.len() as f32;
    let narrow = !shown.pins.is_empty() && glyph(3. + n).x - PILL_GAP - tabs_x < TAB_MIN_W;
    let pins = if narrow { 0. } else { n };
    let mut chips = Vec::new();
    if shown.active.is_none() {
        let mut host = chip(Hit::Host, Rect { x: host_x, y: PILL_Y, w: HOST_W, h: PILL_H }, &shown.session, &shown.host_icon);
        host.detail = shown.host.clone();
        let tabs = tabs(&shown.tabs, tabs_x, glyph(3. + pins).x - PILL_GAP);
        // A tab the row has no room for leaves its speaker to the pill too.
        let drawn = tabs.iter().filter(|c| c.sound).count();
        host.sound = shown.sound || shown.tabs.iter().filter(|t| t.sound).count() > drawn;
        chips.extend([chip(Hit::Sidebar, toggle, "Show the sidebar", "sidebar.left"), host]);
        chips.extend(tabs);
        chips.push(chip(Hit::NewSpace, glyph(3. + pins), "New space", "plus"));
    }
    chips.extend(view_buttons(shown, narrow, glyph(2.), |i| glyph(2. + n - i as f32)));
    let mut agents = chip(Hit::Agents, glyph(1.), "Agents", AGENTS_ICON);
    agents.badge = (shown.waiting > 0).then(|| if shown.waiting > 99 { "99+".to_owned() } else { shown.waiting.to_string() });
    agents.dot = shown.waiting > 0;
    chips.push(agents);
    chips.push(chip(Hit::Palette, glyph(0.), "Command palette", "command"));
    chips.push(chip(Hit::Settings, glyph(-1.), "Settings", "gearshape"));
    Row { chips }
}

/// The view buttons: the pins in their slots (`pin(i)`, the first leftmost) and More in `more`;
/// a shown view lit in its pin, else in More's slot with the arrow on its corner. `narrow`: no pins,
/// only More's slot, holding the shown view or the views glyph, with the arrow.
fn view_buttons(shown: &Shown, narrow: bool, more: Rect, pin: impl Fn(usize) -> Rect) -> Vec<Chip> {
    let active = shown.active.as_ref();
    let view = |b: &ViewButton, rect: Rect| {
        let lit = active.is_some_and(|a| a.mode == b.mode);
        let mut c = chip(Hit::View(b.mode.clone()), rect, &if lit { "Back to Spaces".to_owned() } else { format!("Show {}", b.title) }, &b.icon);
        c.active = lit;
        b.badge.put_on(&mut c);
        c
    };
    let pinned = |a: &ViewButton| shown.pins.iter().any(|p| p.mode == a.mode);
    // With no pins drawn, More stands for theirs too.
    let more_badge = if narrow {
        Badge::any(std::iter::once(&shown.more).chain(shown.pins.iter().filter(|p| active.is_none_or(|a| a.mode != p.mode)).map(|p| &p.badge)))
    } else {
        shown.more.clone()
    };
    let mut chips = Vec::new();
    if !narrow {
        chips.extend(shown.pins.iter().enumerate().map(|(i, b)| view(b, pin(i))));
    }
    match active {
        Some(a) if narrow || !pinned(a) => {
            let mut lit = view(a, more);
            // The lit button stands for More too: its dot shows when another view's does.
            Badge { dot: a.badge.shows() || more_badge.shows(), count: a.badge.count, tint: a.badge.tint.clone().or_else(|| more_badge.tint.clone()) }.put_on(&mut lit);
            chips.extend([lit, chip(Hit::ModeArrow, arrow(more), "More views", "chevron.down")]);
        }
        _ if narrow => {
            let mut c = chip(Hit::Mode, more, "Views", VIEWS_ICON);
            more_badge.put_on(&mut c);
            chips.extend([c, chip(Hit::ModeArrow, arrow(more), "More views", "chevron.down")]);
        }
        _ => {
            let mut c = chip(Hit::Mode, more, "More views", "chevron.down");
            more_badge.put_on(&mut c);
            chips.push(c);
        }
    }
    chips
}

/// The tabs laid from `x` to `end`: `TAB_W` each while all fit, else narrower down to `TAB_MIN_W`;
/// past that the last ones are left out, and the shown tab takes the last place when it was one.
fn tabs(list: &[Tab], x: f32, end: f32) -> Vec<Chip> {
    let room = (end - x).max(0.);
    let n = list.len();
    if n == 0 {
        return vec![];
    }
    let w = ((room - TAB_GAP * (n as f32 - 1.)) / n as f32).clamp(TAB_MIN_W, TAB_W);
    // Count by width, not by dividing: a quotient that is exactly n in reals can floor to n - 1 in f32.
    let fit = (1..=n).take_while(|&k| k as f32 * w + (k as f32 - 1.) * TAB_GAP <= room + 0.5).count();
    let mut picked: Vec<&Tab> = list.iter().take(fit).collect();
    if let (Some(shown), Some(last)) = (list.iter().position(|t| t.shown), fit.checked_sub(1))
        && shown > last
    {
        picked[last] = &list[shown];
    }
    picked.into_iter().enumerate().map(|(i, tab)| {
        let mut c = chip(Hit::Tab(tab.id.clone()), Rect { x: x + i as f32 * (w + TAB_GAP), y: TAB_Y, w, h: TAB_H }, &tab.name, "");
        c.active = tab.shown;
        c.sound = tab.sound;
        c.marks = tab.marks.clone();
        c
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(row: &Row) -> Vec<String> {
        row.chips.iter().map(|c| frame_id(&c.hit).unwrap_or_else(|| "title".into())).collect()
    }
    fn tab(id: &str, panes: usize, shown: bool) -> Tab {
        Tab { id: id.into(), name: format!("space {id}"), marks: vec![Tile::Letters("AI"); panes], shown, sound: false }
    }
    fn shown(tabs: Vec<Tab>, view_mode: bool, needs_you: bool) -> Shown {
        let agents = ViewButton { mode: "agents".into(), title: "Agents".into(), icon: "rectangle.3.group".into(), badge: Badge { dot: needs_you, count: needs_you.then_some(2), tint: None } };
        Shown { session: "rex-style-header".into(), host: "Studio".into(), host_icon: "laptopcomputer".into(), sound: false, tabs, pins: vec![agents.clone()], active: view_mode.then_some(agents), more: Badge::default(), sidebar: false, waiting: 0 }
    }
    fn button(mode: &str) -> ViewButton {
        ViewButton { mode: mode.into(), title: mode.into(), icon: "star".into(), badge: Badge::default() }
    }
    #[test]
    fn a_sounding_space_is_marked_on_its_tab_or_else_on_the_session_pill() {
        let marked = |width: f32, at: usize, elsewhere: bool| {
            let mut s = shown((0..12).map(|i| tab(&i.to_string(), 1, i == 0)).collect(), false, false);
            s.tabs[at].sound = true;
            s.sound = elsewhere;
            row(width, &s).chips.iter().filter(|c| c.sound).filter_map(|c| frame_id(&c.hit)).collect::<Vec<_>>()
        };
        let pill = frame_id(&Hit::Host).unwrap();
        assert_eq!(marked(4000., 11, false), [frame_id(&Hit::Tab("11".into())).unwrap()]);
        assert_eq!(marked(900., 11, false), [pill.clone()], "no room for the tab");
        assert_eq!(marked(4000., 1, true), [pill, frame_id(&Hit::Tab("1".into())).unwrap()]);
    }
    fn at(r: &Row, id: &str) -> Rect {
        r.chips.iter().find(|c| frame_id(&c.hit).as_deref() == Some(id)).unwrap_or_else(|| panic!("no {id} in {:?}", ids(r))).rect
    }

    #[test]
    fn every_pane_kind_has_a_tile() {
        for kind in ["terminal", "agent", "web", "browser", "files", "plugin", "settings", "empty", "unknown"] {
            assert!(!super::kind_tile(kind, None).name().is_empty(), "{kind}");
        }
        assert_eq!(super::kind_tile("settings", None).name(), "settings");
    }

    #[test]
    fn a_session_name_is_an_unused_pair_and_numbered_only_when_every_pair_is_taken() {
        let name = session_name(&[]);
        let (a, n) = name.split_once('-').unwrap();
        assert!(ADJECTIVES.contains(&a) && NOUNS.contains(&n), "{name}");
        let all: Vec<String> = ADJECTIVES.iter().flat_map(|a| NOUNS.iter().map(move |n| format!("{a}-{n}"))).collect();
        let taken: Vec<&str> = all.iter().map(String::as_str).collect();
        assert!(session_name(&taken).ends_with("-2"));
    }

    #[test]
    fn the_row_holds_the_session_pill_a_tab_per_space_then_new_space_the_pins_more_and_the_palette() {
        assert_eq!(LIGHTS_X + 3. * 14. + 2. * 6. <= LIGHTS_W, true, "the lights end before the pill");
        let r = row(1400., &shown(vec![tab("a", 3, false), tab("b", 1, true)], false, false));
        assert_eq!(ids(&r), ["sidebar", "host", "tab-a", "tab-b", "new-space", "view-agents", "more", "agents", "palette", "settings"]);
        assert_eq!(r.chips[0].rect, Rect { x: 88., y: 6., w: 28., h: 28. });
        assert_eq!(r.chips[0].rect, crate::sidebar::top(Rect { x: 0., y: 0., w: crate::sidebar::WIDTH, h: 600. }).toggle, "the button sits where the sidebar's toggle does");
        assert_eq!(r.chips[1].rect, Rect { x: 122., y: 5., w: 150., h: 30. });
        assert_eq!((r.chips[1].label.as_str(), r.chips[1].detail.as_str(), r.chips[1].icon.as_str()), ("rex-style-header", "Studio", "laptopcomputer"));
        assert_eq!(r.chips[2].rect, Rect { x: 282., y: 5., w: 240., h: 30. });
        assert_eq!(r.chips[3].rect.x, 526.);
        assert_eq!((r.chips[2].label.as_str(), r.chips[2].marks.len(), r.chips[2].active), ("space a", 3, false));
        assert!(r.chips[3].active, "the shown space's tab is marked");
        assert_eq!((r.chips[9].rect, r.chips[9].icon.as_str()), (Rect { x: 1362., y: 6., w: 28., h: 28. }, "gearshape"));
        assert_eq!(r.chips[8].rect.x, 1328.);
        assert_eq!((r.chips[7].rect.x, r.chips[7].hit.clone()), (1294., Hit::Agents));
        assert_eq!(r.chips[6].rect.x, 1260.);
        assert_eq!(r.chips[5].rect.x, 1226.);
        assert_eq!(r.chips[4].rect.x, 1192.);
        assert_eq!(r.chips[6].icon, "chevron.down");
    }

    #[test]
    fn a_pinned_view_shows_lit_in_its_slot_and_every_button_stays_where_spaces_puts_it() {
        let mut spaces = shown(vec![tab("a", 1, true)], false, false);
        spaces.pins.push(button("board/main"));
        let mut lit = spaces.clone();
        lit.active = Some(button("board/main"));
        let (s, v) = (row(1400., &spaces), row(1400., &lit));
        assert_eq!(ids(&s), ["sidebar", "host", "tab-a", "new-space", "view-agents", "view-board/main", "more", "agents", "palette", "settings"]);
        assert_eq!(ids(&v), ["view-agents", "view-board/main", "more", "agents", "palette", "settings"]);
        for id in ["view-agents", "view-board/main", "more", "agents", "palette"] {
            assert_eq!(at(&v, id), at(&s, id), "{id} stays put as + hides");
        }
        let board = v.chips.iter().find(|c| c.hit == Hit::View("board/main".into())).unwrap();
        assert!(board.active && board.label == "Back to Spaces");
        assert!(!v.chips[0].active, "only the shown view is lit");
    }

    #[test]
    fn an_unpinned_view_shows_lit_in_mores_slot_with_the_arrow_on_its_corner() {
        let mut v = shown(vec![tab("a", 1, true)], false, false);
        v.active = Some(button("clock/main"));
        let spaces = row(1400., &shown(vec![tab("a", 1, true)], false, false));
        let r = row(1400., &v);
        assert_eq!(ids(&r), ["view-agents", "view-clock/main", "more-arrow", "agents", "palette", "settings"]);
        assert_eq!(at(&r, "view-clock/main"), at(&spaces, "more"));
        assert_eq!(at(&r, "view-agents"), at(&spaces, "view-agents"));
        let slot = at(&spaces, "more");
        assert_eq!(at(&r, "more-arrow"), Rect { x: slot.x + slot.w - ARROW, y: slot.y + slot.h - ARROW, w: ARROW, h: ARROW });
        assert!(r.chips[1].active);
    }

    #[test]
    fn too_narrow_for_the_pins_one_button_holds_the_shown_view_or_the_views_glyph() {
        let mut spaces = shown(vec![tab("a", 1, true)], false, false);
        spaces.pins = (0..8).map(|i| button(&format!("p/{i}"))).collect();
        let wide = row(1400., &spaces);
        assert_eq!(wide.chips.iter().filter(|c| matches!(c.hit, Hit::View(_))).count(), 8);
        let narrow = row(700., &spaces);
        assert_eq!(ids(&narrow), ["sidebar", "host", "tab-a", "new-space", "more", "more-arrow", "agents", "palette", "settings"]);
        assert_eq!(narrow.chips[4].icon, VIEWS_ICON);
        let mut lit = spaces.clone();
        lit.active = Some(button("p/3"));
        let v = row(700., &lit);
        assert_eq!(ids(&v), ["view-p/3", "more-arrow", "agents", "palette", "settings"]);
        assert_eq!(at(&v, "view-p/3"), at(&narrow, "more"), "the lit view takes the one button's slot");
        assert_eq!(at(&v, "more-arrow"), at(&narrow, "more-arrow"));
        // Narrow or not is decided by the Spaces layout, so a mode change never moves a slot.
        for width in (500..1600).step_by(7) {
            let (s, v) = (row(width as f32, &spaces), row(width as f32, &lit));
            let pins = s.chips.iter().filter(|c| matches!(c.hit, Hit::View(_))).count();
            assert!(pins == 0 || pins == 8, "{width}: {pins}");
            assert_eq!(at(&s, "palette"), at(&v, "palette"));
            if pins == 8 {
                assert_eq!(at(&s, "view-p/3"), at(&v, "view-p/3"), "{width}");
            } else {
                assert_eq!(at(&s, "more"), at(&v, "view-p/3"), "{width}");
            }
        }
    }

    #[test]
    fn badges_draw_on_their_buttons_on_more_and_on_the_lit_button() {
        let mut s = shown(vec![tab("a", 1, true)], false, true);
        s.more = Badge::of(&serde_json::json!({"dot": true, "tint": "blue"}));
        let r = row(1400., &s);
        let agents = r.chips.iter().find(|c| c.hit == Hit::View("agents".into())).unwrap();
        assert!(agents.dot && agents.badge.as_deref() == Some("2"));
        let more = r.chips.iter().find(|c| c.hit == Hit::Mode).unwrap();
        assert!(more.dot && more.badge.is_none() && more.tint.as_deref() == Some("blue"));
        // Narrow, the one button carries the pins' badges as a dot.
        s.more = Badge::default();
        s.pins = (0..8).map(|i| if i == 0 { s.pins[0].clone() } else { button(&format!("p/{i}")) }).collect();
        let n = row(600., &s);
        assert!(n.chips.iter().find(|c| c.hit == Hit::Mode).unwrap().dot);
        // An unpinned lit view with no badge of its own shows More's dot.
        s.pins.truncate(1);
        s.pins[0].badge = Badge::default();
        s.more = Badge::of(&serde_json::json!({"count": 3}));
        s.active = Some(button("clock/main"));
        let lit = row(1400., &s);
        assert!(lit.chips.iter().find(|c| c.hit == Hit::View("clock/main".into())).unwrap().dot);
        assert_eq!(Badge::of(&serde_json::json!({})), Badge::default());
        assert_eq!(Badge::of(&serde_json::json!({"count": 120})).count, Some(120));
    }

    #[test]
    fn tabs_narrow_to_fit_then_leave_out_the_last_but_never_the_shown_one() {
        let many: Vec<Tab> = (0..12).map(|i| tab(&i.to_string(), 1, i == 11)).collect();
        let r = row(1000., &shown(many, false, false));
        let tabs: Vec<&Chip> = r.chips.iter().filter(|c| matches!(c.hit, Hit::Tab(_))).collect();
        assert!(tabs.iter().all(|t| t.rect.w == TAB_MIN_W));
        let new = r.chips.iter().find(|c| c.hit == Hit::NewSpace).unwrap().rect;
        assert!(tabs.last().unwrap().rect.x + TAB_MIN_W <= new.x - PILL_GAP);
        assert_eq!(tabs.last().unwrap().hit, Hit::Tab("11".into()), "the shown tab stays in the row");
        for width in 600..=2000 {
            for n in 2..=13 {
                let r = row(width as f32, &shown((0..n).map(|i| tab(&i.to_string(), 1, i == 0)).collect(), false, false));
                let drawn: Vec<&Chip> = r.chips.iter().filter(|c| matches!(c.hit, Hit::Tab(_))).collect();
                if drawn.first().is_some_and(|t| t.rect.w > TAB_MIN_W) {
                    assert_eq!(drawn.len(), n, "at {width} pt all {n} narrowed tabs fit");
                }
            }
        }
        let three = row(1300., &shown((0..3).map(|i| tab(&i.to_string(), 1, i == 0)).collect(), false, false));
        assert!(three.chips.iter().filter(|c| matches!(c.hit, Hit::Tab(_))).all(|t| t.rect.w == TAB_W));
    }

    #[test]
    fn a_tabs_close_button_sits_at_its_right_end_inside_it() {
        let tab = Rect { x: 282., y: 5., w: 100., h: 30. };
        assert_eq!(tab_close(tab), Rect { x: 358., y: 11., w: 18., h: 18. });
    }

    #[test]
    fn a_state_change_moves_no_neighbour() {
        let rects = |r: &Row| r.chips.iter().map(|c| c.rect).collect::<Vec<_>>();
        let plain = row(1200., &shown(vec![tab("a", 1, true)], false, false));
        let busy = row(1200., &Shown { session: "a session name far longer than the pill could ever hold".into(), ..shown(vec![tab("a", 9, true)], false, true) });
        assert_eq!(rects(&plain), rects(&busy));
        assert!(busy.chips.iter().find(|c| c.hit == Hit::View("agents".into())).unwrap().dot);
    }

    #[test]
    fn a_tile_names_the_harness_then_the_program_then_the_kind() {
        let leaf = |kind: &str, harness: Option<&str>, program: Option<&str>| Leaf {
            id: "p".into(), kind: kind.into(), label: String::new(), term: None, url: None, scope: None, agent: None,
            harness: harness.map(Into::into), name: None, title: None, status: None, visited: vec![], mirror: None, quiet: false, pinned: false, files: None, page: None,
            program: program.map(|name| wheel_proto::TermProgram { name: name.into(), path: String::new(), argv0: name.into(), script: None }),
        };
        assert_eq!(tile(&leaf("agent", Some("claude"), None)).name(), "claude");
        assert_eq!(tile(&leaf("terminal", Some("codex"), Some("node"))).name(), "codex", "the harness wins over the program running it");
        assert_eq!(tile(&leaf("terminal", None, Some("nvim"))).name(), "neovim");
        assert_eq!(tile(&leaf("terminal", None, Some("zsh"))).name(), "terminal", "a shell at its prompt draws the terminal's tile");
        assert_eq!(tile(&leaf("empty", None, None)).name(), "empty");
        assert_eq!(tile(&leaf("terminal", None, Some("frobnicate"))).name(), "terminal");
        assert_eq!(tile(&leaf("browser", None, None)).name(), "browser");
        assert_eq!(tile(&leaf("web", None, Some("nvim"))).name(), "≡", "only a terminal's program counts");
        assert_eq!(tile(&leaf("agent", Some("gemini-cli"), None)).name(), "AI");
        assert_eq!(tile(&leaf("files", None, None)).name(), "F");
    }

    #[test]
    fn with_the_sidebar_the_row_holds_nothing() {
        let row = row(1200., &Shown { sidebar: true, ..shown(vec![tab("a", 1, true), tab("b", 2, false)], false, false) });
        assert!(row.chips.is_empty(), "the sidebar lists the spaces and holds the buttons: {:?}", row.chips);
    }
}
