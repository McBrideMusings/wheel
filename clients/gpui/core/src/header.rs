//! The window's title row (ADR-0061), drawn under a transparent title bar as Rex draws its header.
//! In Spaces mode it holds the traffic lights, the sidebar button, the session pill (the host's mark, the
//! session's name, the host under it), a tab per space of the session (a tile per pane, then the
//! space's name), and at the right end three glyph buttons: +, the eye and ⌘. In Agents and every
//! plugin view (ADR-0064) it holds only the lights, the eye and ⌘, each where Spaces mode puts it.
//! While the sidebar shows it holds nothing, as Rex's does: the sidebar lists the spaces and the grid rises to the window's top.
//! Every control holds a fixed size and place, so a state change moves no neighbour.
use crate::layout::{Leaf, Rect};
use crate::tab_icons::{self, Glyph};

/// The row's height, the same in every mode so the grid never moves when the mode changes.
pub const HEIGHT: f32 = 40.0;
/// The width the traffic lights take at the left end, and where AppKit places the first light
/// (`TitlebarOptions::traffic_light_position`): 14 pt in, centred on the row (a light is 14 pt).
pub const LIGHTS_W: f32 = 80.0;
pub const LIGHTS_X: f32 = 14.0;
pub const LIGHTS_Y: f32 = (HEIGHT - 14.0) / 2.0;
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
pub const MODES: [(&str, &str, &str); 2] = [
    ("spaces", "Spaces", "square.grid.2x2"),
    ("agents", "Agents", "rectangle.3.group"),
];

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

/// The tile of `kind` with no program to name: the harness's mark, else the browser's tile or
/// the kind's lettermark, else (a terminal, an empty pane) the terminal's.
pub fn kind_tile(kind: &str, harness: Option<&str>) -> Tile {
    if let Some(glyph) = harness.and_then(tab_icons::for_harness) {
        return Tile::Glyph(glyph);
    }
    Tile::Letters(match kind {
        "agent" => "AI",
        "web" => "≡",
        "plugin" => "◇",
        "browser" => return Tile::Glyph(tab_icons::own("browser")),
        _ => return Tile::Glyph(tab_icons::own("terminal")),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    /// The session pill: the host's mark, the session and the host; a press opens the switcher.
    Host,
    /// A space's tab, by the space's id; a press shows the space.
    Tab(String),
    /// The eye; a press shows Agents mode, or from any other mode Spaces again.
    Eye,
    Sidebar,
    SessionMenu,
    Mode,
    /// A `[[title.button]]` entry, by id.
    Plugin(String),
    /// The window's title.
    Title,
    Processes,
    Palette,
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
    /// The eye while a mode other than Spaces shows; the pin while it is on; the shown space's tab.
    pub active: bool,
    /// The SF Symbol a button or the session pill draws; empty for ⌘K, the title and a tab.
    pub icon: String,
    /// A tab's pane tiles, in the space's order.
    pub marks: Vec<Tile>,
    pub badge: Option<String>,
    pub tint: Option<String>,
    /// The eye's orange dot: some agent needs the person.
    pub dot: bool,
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
        Hit::Eye => "eye".into(),
        Hit::Sidebar => "sidebar".into(),
        Hit::SessionMenu => "session".into(),
        Hit::Mode => "mode".into(),
        Hit::Plugin(id) => format!("plugin-{id}"),
        Hit::Processes => "processes".into(),
        Hit::Palette => "palette".into(),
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
}

/// What the row shows: the session and its host, the session's spaces, the mode.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub session: String,
    pub host: String,
    /// The host's SF Symbol: a Mac or a rack.
    pub host_icon: String,
    pub tabs: Vec<Tab>,
    /// A mode other than Spaces shows: Agents or a plugin view.
    pub view_mode: bool,
    pub needs_you: bool,
    /// The sidebar shows: it lists the spaces and holds the eye, ⌘ and +, so the row holds nothing. Spaces mode only.
    pub sidebar: bool,
}

fn chip(hit: Hit, rect: Rect, label: &str, icon: &str) -> Chip {
    Chip { hit, rect, label: label.to_owned(), detail: String::new(), active: false, icon: icon.to_owned(), marks: vec![], badge: None, tint: None, dot: false, enabled: true, pressable: true }
}

/// The row for a window `width` points wide; empty while the sidebar shows.
pub fn row(width: f32, shown: &Shown) -> Row {
    if shown.sidebar {
        return Row { chips: vec![] };
    }
    let glyph = |i: f32| Rect { x: width - GLYPH_TRAILING - GLYPH - i * (GLYPH + GLYPH_GAP), y: GLYPH_Y, w: GLYPH, h: GLYPH };
    let mut eye = chip(Hit::Eye, glyph(1.), if shown.view_mode { "Back to the spaces" } else { "Agents" }, "eye");
    eye.active = shown.view_mode;
    eye.dot = shown.needs_you;
    let palette = chip(Hit::Palette, glyph(0.), "Command palette", "command");
    if shown.view_mode {
        return Row { chips: vec![eye, palette] };
    }
    // The sidebar button sits where the sidebar's own toggle does, so it never moves as the sidebar opens.
    let toggle = Rect { x: LIGHTS_W + 8., y: GLYPH_Y, w: GLYPH, h: GLYPH };
    let host_x = toggle.x + GLYPH + GLYPH_GAP;
    let mut host = chip(Hit::Host, Rect { x: host_x, y: PILL_Y, w: HOST_W, h: PILL_H }, &shown.session, &shown.host_icon);
    host.detail = shown.host.clone();
    let mut chips = vec![chip(Hit::Sidebar, toggle, "Show the sidebar", "sidebar.left"), host];
    chips.extend(tabs(&shown.tabs, host_x + HOST_W + PILL_GAP, glyph(2.).x - PILL_GAP));
    chips.extend([chip(Hit::NewSpace, glyph(2.), "New space", "plus"), eye, palette]);
    Row { chips }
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
        Tab { id: id.into(), name: format!("space {id}"), marks: vec![Tile::Letters("AI"); panes], shown }
    }
    fn shown(tabs: Vec<Tab>, view_mode: bool, needs_you: bool) -> Shown {
        Shown { session: "rex-style-header".into(), host: "Studio".into(), host_icon: "laptopcomputer".into(), tabs, view_mode, needs_you, sidebar: false }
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
    fn the_row_holds_the_session_pill_a_tab_per_space_then_new_space_the_eye_and_the_palette() {
        assert_eq!(LIGHTS_X + 3. * 14. + 2. * 6. <= LIGHTS_W, true, "the lights end before the pill");
        let r = row(1400., &shown(vec![tab("a", 3, false), tab("b", 1, true)], false, false));
        assert_eq!(ids(&r), ["sidebar", "host", "tab-a", "tab-b", "new-space", "eye", "palette"]);
        assert_eq!(r.chips[0].rect, Rect { x: 88., y: 6., w: 28., h: 28. });
        assert_eq!(r.chips[0].rect, crate::sidebar::top(Rect { x: 0., y: 0., w: crate::sidebar::WIDTH, h: 600. }).toggle, "the button sits where the sidebar's toggle does");
        assert_eq!(r.chips[1].rect, Rect { x: 122., y: 5., w: 150., h: 30. });
        assert_eq!((r.chips[1].label.as_str(), r.chips[1].detail.as_str(), r.chips[1].icon.as_str()), ("rex-style-header", "Studio", "laptopcomputer"));
        assert_eq!(r.chips[2].rect, Rect { x: 282., y: 5., w: 240., h: 30. });
        assert_eq!(r.chips[3].rect.x, 526.);
        assert_eq!((r.chips[2].label.as_str(), r.chips[2].marks.len(), r.chips[2].active), ("space a", 3, false));
        assert!(r.chips[3].active, "the shown space's tab is marked");
        assert_eq!(r.chips[6].rect, Rect { x: 1362., y: 6., w: 28., h: 28. });
        assert_eq!(r.chips[5].rect.x, 1328.);
        assert_eq!(r.chips[4].rect.x, 1294.);
    }

    #[test]
    fn a_view_keeps_only_the_eye_and_the_palette_where_spaces_puts_them() {
        let spaces = row(1400., &shown(vec![tab("a", 1, true)], false, false));
        let view = row(1400., &shown(vec![tab("a", 1, true)], true, true));
        assert_eq!(ids(&view), ["eye", "palette"]);
        let at = |r: &Row, id: &str| r.chips.iter().find(|c| frame_id(&c.hit).as_deref() == Some(id)).unwrap().rect;
        assert_eq!(at(&view, "eye"), at(&spaces, "eye"), "the eye stays put as + hides");
        assert_eq!(at(&view, "palette"), at(&spaces, "palette"));
        let eye = &view.chips[0];
        assert!(eye.active && eye.dot && eye.label == "Back to the spaces");
    }

    #[test]
    fn tabs_narrow_to_fit_then_leave_out_the_last_but_never_the_shown_one() {
        let many: Vec<Tab> = (0..12).map(|i| tab(&i.to_string(), 1, i == 11)).collect();
        let r = row(1000., &shown(many, false, false));
        let tabs: Vec<&Chip> = r.chips.iter().filter(|c| matches!(c.hit, Hit::Tab(_))).collect();
        assert!(tabs.iter().all(|t| t.rect.w == TAB_MIN_W));
        let eye = r.chips.iter().find(|c| c.hit == Hit::Eye).unwrap().rect;
        assert!(tabs.last().unwrap().rect.x + TAB_MIN_W <= eye.x - PILL_GAP);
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
        let three = row(1200., &shown((0..3).map(|i| tab(&i.to_string(), 1, i == 0)).collect(), false, false));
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
        assert!(busy.chips.iter().find(|c| c.hit == Hit::Eye).unwrap().dot);
    }

    #[test]
    fn a_tile_names_the_harness_then_the_program_then_the_kind() {
        let leaf = |kind: &str, harness: Option<&str>, program: Option<&str>| Leaf {
            id: "p".into(), kind: kind.into(), label: String::new(), term: None, url: None, scope: None, agent: None,
            harness: harness.map(Into::into), name: None, title: None, status: None, visited: vec![], mirror: None, quiet: false,
            program: program.map(|name| wheel_proto::TermProgram { name: name.into(), path: String::new(), argv0: name.into(), script: None }),
        };
        assert_eq!(tile(&leaf("agent", Some("claude"), None)).name(), "claude");
        assert_eq!(tile(&leaf("terminal", Some("codex"), Some("node"))).name(), "codex", "the harness wins over the program running it");
        assert_eq!(tile(&leaf("terminal", None, Some("nvim"))).name(), "neovim");
        assert_eq!(tile(&leaf("terminal", None, Some("zsh"))).name(), "terminal", "a shell at its prompt draws the terminal's tile");
        assert_eq!(tile(&leaf("empty", None, None)).name(), "terminal");
        assert_eq!(tile(&leaf("terminal", None, Some("frobnicate"))).name(), "terminal");
        assert_eq!(tile(&leaf("browser", None, None)).name(), "browser");
        assert_eq!(tile(&leaf("web", None, Some("nvim"))).name(), "≡", "only a terminal's program counts");
        assert_eq!(tile(&leaf("agent", Some("gemini-cli"), None)).name(), "AI");
    }

    #[test]
    fn with_the_sidebar_the_row_holds_nothing() {
        let row = row(1200., &Shown { sidebar: true, ..shown(vec![tab("a", 1, true), tab("b", 2, false)], false, false) });
        assert!(row.chips.is_empty(), "the sidebar lists the spaces and holds the buttons: {:?}", row.chips);
    }
}
