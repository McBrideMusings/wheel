//! The window's title row (ADR-0061), drawn under a transparent title bar as Rex draws its header.
//! In Spaces and Agents mode it holds the traffic lights, the sidebar button, the session pill (the host's mark, the
//! session's name, the host under it), a tab per space of the session (a tile per pane, then the
//! space's name), and at the right end three glyph buttons: the eye, ⌘ and +.
//! Orchestrator mode keeps its own row: the sidebar button, the session and mode menus, the left
//! `[[title.button]]` entries, the title with the topic line under it, then the right entries, the
//! queue tray, Processes, ⌘K, the pin, New Space and the settings gear. Every control holds a fixed
//! size and place, so a state change moves no neighbour. wheeld merges the machine's and the
//! project's entries by id before they get here; an entry marked `hidden` removes the built-in of
//! that id from the Orchestrator row.
use crate::layout::Rect;
use wheel_proto::{TitleButtonInfo, TitleSide};

/// The row's height, the same in every mode so the grid never moves when the mode changes.
pub const HEIGHT: f32 = 40.0;
/// The width the traffic lights take at the left end, and where AppKit places the first light
/// (`TitlebarOptions::traffic_light_position`): 14 pt in, centred on the row (a light is 14 pt).
pub const LIGHTS_W: f32 = 80.0;
pub const LIGHTS_X: f32 = 14.0;
pub const LIGHTS_Y: f32 = (HEIGHT - 14.0) / 2.0;
/// The Orchestrator row's button slot (minWidth 28, minHeight 26).
pub const BUTTON_W: f32 = 28.0;
pub const BUTTON_H: f32 = 26.0;
pub const BUTTON_Y: f32 = (HEIGHT - BUTTON_H) / 2.0;
/// The Orchestrator row's left spacing, right spacing, trailing padding, and the spacer before
/// the right group.
pub const GAP: f32 = 6.0;
pub const RIGHT_GAP: f32 = 2.0;
pub const TRAILING: f32 = 10.0;
pub const SPACER: f32 = 8.0;
/// The window title's leading padding.
pub const TITLE_LEAD: f32 = 4.0;
/// Orchestrator mode's two lines, the title's then the topic line's, centred in the row.
pub const TITLE_H: f32 = 17.0;
pub const TOPIC_H: f32 = 15.0;
pub const TITLE_Y: f32 = (HEIGHT - TITLE_H - TOPIC_H) / 2.0;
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
pub const MODES: [(&str, &str, &str); 3] = [
    ("spaces", "Spaces", "square.grid.2x2"),
    ("agents", "Agents", "rectangle.3.group"),
    ("orchestrator", "Orchestrator", "bubble.left.and.text.bubble.right"),
];

/// The lettermark a pane's tile shows: the agent's harness (CC, CX, π), else the pane's kind.
pub fn tile_mark(kind: &str, harness: Option<&str>) -> &'static str {
    match (kind, harness) {
        (_, Some("claude")) => "CC",
        (_, Some("codex")) => "CX",
        (_, Some("pi")) => "π",
        ("agent", _) => "AI",
        ("terminal", _) => ">_",
        ("browser", _) => "◎",
        ("web", _) => "≡",
        ("plugin", _) => "◇",
        _ => "·",
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    /// The session pill: the host's mark, the session and the host; a press opens the switcher.
    Host,
    /// A space's tab, by the space's id; a press shows the space.
    Tab(String),
    /// The eye; a press shows Agents mode, or Spaces mode again.
    Eye,
    Sidebar,
    SessionMenu,
    Mode,
    /// A `[[title.button]]` entry, by id.
    Plugin(String),
    /// The window's title.
    Title,
    Processes,
    /// Orchestrator mode's queue tray (ADR-0054).
    Queue,
    /// Orchestrator mode's topic line under the title; a press opens the topic's notes.
    Topic,
    Palette,
    Pin,
    NewSpace,
    /// The gear at the Orchestrator row's right end; a press opens Settings.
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
    /// The eye while Agents mode shows; the pin while it is on; the shown space's tab.
    pub active: bool,
    /// The SF Symbol a button or the session pill draws; empty for ⌘K, the title and a tab.
    pub icon: String,
    /// A tab's pane tiles: each pane's lettermark, in the space's order.
    pub marks: Vec<String>,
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
        Hit::Queue => "queue".into(),
        Hit::Topic => "topic".into(),
        Hit::Palette => "palette".into(),
        Hit::Pin => "pin".into(),
        Hit::NewSpace => "new-space".into(),
        Hit::Settings => "settings".into(),
        Hit::Title => return None,
    })
}

/// The session button's width in the Orchestrator row while it carries a server's mark and the session's name.
pub const SESSION_W: f32 = 132.;

/// What the Orchestrator row's session button shows when the app knows more than one server:
/// the server's symbol, its colour's name, and the shown session's name.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerMark {
    pub icon: String,
    pub tint: Option<String>,
    pub session: String,
}

/// One space's tab: its id, its name, the lettermark of each pane that holds something, and
/// whether the window shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tab {
    pub id: String,
    pub name: String,
    pub marks: Vec<String>,
    pub shown: bool,
}

/// What the Spaces and Agents row shows: the session and its host, the session's spaces, the mode.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub session: String,
    pub host: String,
    /// The host's SF Symbol: a Mac or a rack.
    pub host_icon: String,
    pub tabs: Vec<Tab>,
    pub agents_mode: bool,
    /// Whether the shown space offers Agents mode: a `[[mode]]` entry can hide it, and the eye then
    /// stays in its place disabled.
    pub agents_offered: bool,
    pub needs_you: bool,
    /// The sidebar shows: the pills start right of it, and the eye, ⌘ and + are in the sidebar's top row.
    pub sidebar: bool,
}

fn chip(hit: Hit, rect: Rect, label: &str, icon: &str) -> Chip {
    Chip { hit, rect, label: label.to_owned(), detail: String::new(), active: false, icon: icon.to_owned(), marks: vec![], badge: None, tint: None, dot: false, enabled: true, pressable: true }
}

fn slot(x: f32) -> Rect {
    Rect { x, y: BUTTON_Y, w: BUTTON_W, h: BUTTON_H }
}

fn button(hit: Hit, x: f32, icon: &str, label: &str) -> Chip {
    chip(hit, slot(x), label, icon)
}

fn plugin(info: &TitleButtonInfo, x: f32) -> Chip {
    Chip {
        badge: info.badge.clone(),
        tint: info.tint.clone(),
        enabled: info.enabled,
        pressable: info.has_command,
        ..chip(Hit::Plugin(info.id.clone()), slot(x), if info.tip.is_empty() { &info.id } else { &info.tip }, &info.icon)
    }
}

/// The Spaces and Agents row for a window `width` points wide.
pub fn row(width: f32, shown: &Shown) -> Row {
    // The sidebar button sits where the sidebar's own toggle does, so it never moves as the sidebar opens.
    let toggle = Rect { x: LIGHTS_W + 8., y: GLYPH_Y, w: GLYPH, h: GLYPH };
    let host_x = if shown.sidebar { crate::racks::desktop::SIDEBAR_WIDTH + PILL_GAP } else { toggle.x + GLYPH + GLYPH_GAP };
    let mut host = chip(Hit::Host, Rect { x: host_x, y: PILL_Y, w: HOST_W, h: PILL_H }, &shown.session, &shown.host_icon);
    host.detail = shown.host.clone();
    let glyph = |i: f32| Rect { x: width - GLYPH_TRAILING - GLYPH - i * (GLYPH + GLYPH_GAP), y: GLYPH_Y, w: GLYPH, h: GLYPH };
    let tabs_x = host_x + HOST_W + PILL_GAP;
    let tabs_end = if shown.sidebar { width - GLYPH_TRAILING } else { glyph(2.).x - PILL_GAP };
    let mut chips = if shown.sidebar { vec![] } else { vec![chip(Hit::Sidebar, toggle, "Show the sidebar", "sidebar.left")] };
    chips.push(host);
    chips.extend(tabs(&shown.tabs, tabs_x, tabs_end));
    if !shown.sidebar {
        let mut eye = chip(Hit::Eye, glyph(2.), if shown.agents_mode { "Back to the spaces" } else { "Agents" }, "eye");
        eye.active = shown.agents_mode;
        eye.dot = shown.needs_you;
        eye.enabled = shown.agents_offered || shown.agents_mode;
        chips.extend([eye, chip(Hit::Palette, glyph(1.), "Command palette", "command"), chip(Hit::NewSpace, glyph(0.), "New space", "plus")]);
    }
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
    if let (Some(shown), Some(last)) = (list.iter().position(|t| t.shown), fit.checked_sub(1)) {
        if shown > last {
            picked[last] = &list[shown];
        }
    }
    picked.into_iter().enumerate().map(|(i, tab)| {
        let mut c = chip(Hit::Tab(tab.id.clone()), Rect { x: x + i as f32 * (w + TAB_GAP), y: TAB_Y, w, h: TAB_H }, &tab.name, "");
        c.active = tab.shown;
        c.marks = tab.marks.clone();
        c
    }).collect()
}

/// The Orchestrator row for a window `width` points wide. `plugins` are the space's merged
/// entries; `space` says whether a space is shown and `space_name` is its name; `queue` is the
/// queue tray's badge count and tone once its feed has a value (the tray holds its slot, unbadged,
/// before that); `topic` is the orchestrator's current topic's title.
#[allow(clippy::too_many_arguments)]
pub fn orchestrator_row(width: f32, plugins: &[TitleButtonInfo], space: bool, space_name: &str, pinned: bool, queue: Option<(usize, &str)>, topic: Option<&str>, server: Option<&ServerMark>) -> Row {
    let hidden = |id: &str| plugins.iter().any(|p| p.hidden && p.id == id);
    let shown: Vec<&TitleButtonInfo> = plugins.iter().filter(|p| !p.hidden).collect();
    let mut chips = vec![];
    let mut x = LIGHTS_W + GAP;
    let mut left = |mut chip: Chip, chips: &mut Vec<Chip>| {
        chip.rect.x = x;
        x += chip.rect.w + GAP;
        chips.push(chip);
    };
    // Orchestrator mode has one agent and no spaces to list: the sidebar button holds its place, disabled.
    if !hidden("sidebar") {
        let mut sidebar = button(Hit::Sidebar, 0., "sidebar.left", "Show the sidebar");
        sidebar.enabled = false;
        left(sidebar, &mut chips);
    }
    // With more than one server the session button shows the server's mark and the session's
    // name, at a fixed width so the name never moves the buttons after it.
    left(match server {
        Some(mark) => Chip { rect: Rect { w: SESSION_W, ..slot(0.) }, tint: mark.tint.clone(), ..button(Hit::SessionMenu, 0., &mark.icon, &mark.session) },
        None => button(Hit::SessionMenu, 0., "rectangle.stack", "Session"),
    }, &mut chips);
    if !hidden("mode") {
        let icon = MODES.iter().find(|m| m.0 == "orchestrator").map(|m| m.2).unwrap_or("square.grid.2x2");
        left(button(Hit::Mode, 0., icon, "Mode: what this window shows"), &mut chips);
    }
    if space {
        for info in shown.iter().filter(|p| p.side == TitleSide::Left) {
            left(plugin(info, 0.), &mut chips);
        }
    }
    let left_end = x - GAP;
    // The right group, laid from the right edge in: the gear, New Space, the pin, ⌘K, Processes, the right entries, the queue tray.
    let mut right_chips: Vec<Chip> = vec![];
    let mut rx = width - TRAILING;
    let mut right = |mut chip: Chip, right_chips: &mut Vec<Chip>| {
        rx -= BUTTON_W;
        chip.rect.x = rx;
        right_chips.push(chip);
        rx -= RIGHT_GAP;
    };
    if !hidden("settings") {
        right(button(Hit::Settings, 0., "gearshape", "Settings"), &mut right_chips);
    }
    if !hidden("new-space") {
        right(button(Hit::NewSpace, 0., "plus", "New space from a folder"), &mut right_chips);
    }
    if !hidden("pin") {
        let mut chip = button(Hit::Pin, 0., if pinned { "pin.fill" } else { "pin" }, if pinned { "Unpin" } else { "Pin on top" });
        chip.active = pinned;
        right(chip, &mut right_chips);
    }
    if !hidden("palette") {
        right(button(Hit::Palette, 0., "", "Command palette: spaces, panes, artifacts and actions"), &mut right_chips);
    }
    if space {
        if !hidden("processes") {
            right(button(Hit::Processes, 0., "list.bullet.rectangle", "Processes started from this space's panes"), &mut right_chips);
        }
        for info in shown.iter().filter(|p| p.side == TitleSide::Right).rev() {
            right(plugin(info, 0.), &mut right_chips);
        }
        // The tray holds its slot whether or not the queue is read or anything waits; the badge shows only a count above zero.
        let (count, tone) = queue.unwrap_or((0, "gray"));
        let mut chip = button(Hit::Queue, 0., "tray.full", "Queue: what waits on you");
        chip.badge = (count > 0).then(|| count.to_string());
        chip.tint = Some(tone.to_owned());
        right(chip, &mut right_chips);
    }
    let right_start = rx + RIGHT_GAP;
    right_chips.reverse();
    // Two lines in every state, so the title stays put when a topic is set or cleared.
    let x0 = left_end + GAP + TITLE_LEAD;
    let w = (right_start - SPACER - x0).max(0.);
    let mut title = chip(Hit::Title, Rect { x: x0, y: TITLE_Y, w, h: TITLE_H }, space_name, "");
    title.pressable = false;
    chips.push(title);
    if let Some(topic) = topic {
        chips.push(chip(Hit::Topic, Rect { x: x0, y: TITLE_Y + TITLE_H, w, h: TOPIC_H }, topic, "doc.text"));
    }
    chips.extend(right_chips);
    Row { chips }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wheel_proto::SettingOrigin;

    fn entry(id: &str, side: TitleSide, has_command: bool) -> TitleButtonInfo {
        TitleButtonInfo { id: id.into(), side, hidden: false, icon: "star".into(), tip: format!("{id} tip"), tint: None, badge: None, enabled: true, has_command, origin: SettingOrigin::Machine }
    }
    fn hidden(id: &str) -> TitleButtonInfo {
        TitleButtonInfo { id: id.into(), side: TitleSide::Left, hidden: true, icon: String::new(), tip: String::new(), tint: None, badge: None, enabled: true, has_command: false, origin: SettingOrigin::Machine }
    }
    fn ids(row: &Row) -> Vec<String> {
        row.chips.iter().map(|c| frame_id(&c.hit).unwrap_or_else(|| "title".into())).collect()
    }
    fn tab(id: &str, panes: usize, shown: bool) -> Tab {
        Tab { id: id.into(), name: format!("space {id}"), marks: vec!["CC".into(); panes], shown }
    }
    fn shown(tabs: Vec<Tab>, agents_mode: bool, needs_you: bool) -> Shown {
        Shown { session: "rex-style-header".into(), host: "Studio".into(), host_icon: "laptopcomputer".into(), tabs, agents_mode, agents_offered: true, needs_you, sidebar: false }
    }

    #[test]
    fn a_hidden_agents_mode_disables_the_eye_in_its_place() {
        let open = row(1200., &shown(vec![], false, false));
        let hidden = row(1200., &Shown { agents_offered: false, ..shown(vec![], false, false) });
        let eye = |r: &Row| r.chips.iter().find(|c| c.hit == Hit::Eye).cloned().unwrap();
        assert!(eye(&open).enabled && !eye(&hidden).enabled);
        assert_eq!(eye(&open).rect, eye(&hidden).rect, "the eye keeps its place");
        let showing = row(1200., &Shown { agents_offered: false, ..shown(vec![], true, false) });
        assert!(eye(&showing).enabled, "the eye still leads back out of Agents mode");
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
    fn the_row_holds_the_session_pill_a_tab_per_space_then_the_eye_the_palette_and_new_space() {
        assert_eq!(LIGHTS_X + 3. * 14. + 2. * 6. <= LIGHTS_W, true, "the lights end before the pill");
        let r = row(1400., &shown(vec![tab("a", 3, false), tab("b", 1, true)], false, false));
        assert_eq!(ids(&r), ["sidebar", "host", "tab-a", "tab-b", "eye", "palette", "new-space"]);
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
    fn a_state_change_moves_no_neighbour() {
        let rects = |r: &Row| r.chips.iter().map(|c| c.rect).collect::<Vec<_>>();
        let plain = row(1200., &shown(vec![tab("a", 1, true)], false, false));
        let busy = row(1200., &Shown { session: "a session name far longer than the pill could ever hold".into(), ..shown(vec![tab("a", 9, true)], true, true) });
        assert_eq!(rects(&plain), rects(&busy));
        let eye = busy.chips.iter().find(|c| c.hit == Hit::Eye).unwrap();
        assert!(eye.active && eye.dot);
    }

    #[test]
    fn the_orchestrator_row_keeps_its_buttons_and_the_topic_line_under_the_title() {
        let r = orchestrator_row(1200., &[], true, "Orchestrator", false, Some((3, "red")), Some("wheel · reload"), None);
        assert_eq!(ids(&r), ["sidebar", "session", "mode", "title", "topic", "queue", "processes", "palette", "pin", "new-space", "settings"]);
        assert!(!r.chips[0].enabled, "the sidebar button holds its place, disabled");
        let tray = r.chips.iter().find(|c| c.hit == Hit::Queue).unwrap();
        assert_eq!((tray.badge.as_deref(), tray.tint.as_deref()), (Some("3"), Some("red")));
        let title = r.chips[3].rect;
        assert_eq!((r.chips[4].rect.x, r.chips[4].rect.y), (title.x, title.y + title.h));
        assert!(r.chips[4].rect.y + r.chips[4].rect.h <= HEIGHT);
        let bare = orchestrator_row(1200., &[], true, "Orchestrator", false, None, None, None);
        assert_eq!(bare.chips[3].rect, title, "the title stays put with no topic");
        assert!(bare.chips.iter().find(|c| c.hit == Hit::Queue).unwrap().badge.is_none());
        assert_eq!(bare.chips.last().unwrap().rect.x + BUTTON_W, 1190.);
    }

    #[test]
    fn orchestrator_entries_take_their_side_and_hidden_ones_remove_built_ins() {
        let plugins = vec![entry("vpn", TitleSide::Right, true), hidden("pin"), entry("deploy", TitleSide::Left, false)];
        let r = orchestrator_row(1200., &plugins, true, "o", false, None, None, None);
        assert_eq!(ids(&r), ["sidebar", "session", "mode", "plugin-deploy", "title", "queue", "plugin-vpn", "processes", "palette", "new-space", "settings"]);
        let deploy = &r.chips[3];
        assert!(!deploy.pressable && deploy.label == "deploy tip");
        let mark = ServerMark { icon: "server.rack".into(), tint: Some("blue".into()), session: "a long session name".into() };
        let marked = orchestrator_row(1200., &[], true, "o", false, None, None, Some(&mark));
        assert_eq!(marked.chips[1].rect.w, SESSION_W);
        assert_eq!(marked.chips[2].rect.x - r.chips[2].rect.x, SESSION_W - BUTTON_W);
    }

    #[test]
    fn a_tile_names_the_harness_before_the_kind() {
        assert_eq!(tile_mark("agent", Some("claude")), "CC");
        assert_eq!(tile_mark("terminal", Some("codex")), "CX");
        assert_eq!(tile_mark("agent", Some("pi")), "π");
        assert_eq!(tile_mark("terminal", None), ">_");
    }

    #[test]
    fn with_the_sidebar_the_eye_palette_and_new_leave_the_row_and_the_pills_start_right_of_it() {
        let row = row(1200., &Shown { sidebar: true, ..shown(vec![tab("a", 1, true)], false, false) });
        assert!(row.chips.iter().all(|c| !matches!(c.hit, Hit::Sidebar | Hit::Eye | Hit::Palette | Hit::NewSpace)), "the sidebar's top row holds them");
        let host = row.chips.iter().find(|c| c.hit == Hit::Host).unwrap();
        assert!(host.rect.x > crate::racks::desktop::SIDEBAR_WIDTH);
    }
}
