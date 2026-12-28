//! Which icon buttons a pane's header draws (HeaderControls.swift): each control's place, the
//! person's choice of top bar, ⋯ menu or off, one choice for every kind of pane, kept in this
//! client's own file (the header is this client's drawing, so no server holds it), and the level a
//! narrow header falls to, where it drops controls group by group and the ⋯ menu offers each one
//! it dropped.
use std::collections::BTreeMap;

/// A control a pane's header can draw as an icon button, in the order Settings lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Info,
    /// Start the pane again on what it is on (`pane_reload`); a browser reloads this client's page.
    Reload,
    SplitRight,
    SplitDown,
    /// Keep the pane's page loaded while no window shows it (`pane_pin`).
    Pin,
    /// Split right and show the same thing in the new pane: the same agent, a shell, the same page.
    Duplicate,
    Pop,
    Background,
    Zoom,
    Screenshot,
    /// Start filming the pane; while it films, stop and copy the movie.
    Record,
    Close,
}

impl Control {
    /// The order the header draws the bar in. By default it holds copy pane image, record pane, pin, split right,
    /// split down, duplicate, maximize and close.
    pub const BAR: [Control; 12] = [Control::Info, Control::Reload, Control::Screenshot, Control::Record, Control::Pin, Control::Pop, Control::Background, Control::SplitRight, Control::SplitDown, Control::Duplicate, Control::Zoom, Control::Close];

    pub const ALL: [Control; 12] = [Control::Info, Control::Reload, Control::SplitRight, Control::SplitDown, Control::Pin, Control::Duplicate, Control::Pop, Control::Background, Control::Zoom, Control::Screenshot, Control::Record, Control::Close];

    /// Where the control is offered while the person has chosen nothing for it (ADR-0060).
    pub fn default_placement(self) -> Placement {
        match self {
            Control::Screenshot | Control::Record | Control::SplitRight | Control::SplitDown | Control::Duplicate | Control::Zoom | Control::Close | Control::Pin => Placement::Bar,
            _ => Placement::Menu,
        }
    }

    /// The name the Swift client stores it under.
    pub fn name(self) -> &'static str {
        match self {
            Control::Info => "info",
            Control::Reload => "reload",
            Control::SplitRight => "splitRight",
            Control::SplitDown => "splitDown",
            Control::Duplicate => "duplicate",
            Control::Pin => "pin",
            Control::Pop => "pop",
            Control::Background => "background",
            Control::Zoom => "zoom",
            Control::Screenshot => "screenshot",
            Control::Record => "record",
            Control::Close => "close",
        }
    }
    pub fn named(name: &str) -> Option<Control> {
        Control::ALL.into_iter().find(|c| c.name() == name)
    }
    pub fn title(self) -> &'static str {
        match self {
            Control::Info => "Pane info",
            Control::Reload => "Reload",
            Control::SplitRight => "Split right",
            Control::SplitDown => "Split down",
            Control::Duplicate => "Duplicate",
            Control::Pin => "Pin",
            Control::Pop => "Pop out",
            Control::Background => "Background",
            Control::Zoom => "Zoom",
            Control::Screenshot => "Copy pane image",
            Control::Record => "Record pane",
            Control::Close => "Close",
        }
    }
    pub fn symbol(self) -> &'static str {
        match self {
            Control::Info => "info.circle",
            Control::Reload => "arrow.clockwise",
            Control::SplitRight => "square.split.2x1",
            Control::SplitDown => "square.split.1x2",
            Control::Duplicate => "plus.square.on.square",
            Control::Pin => "pin",
            Control::Pop => "rectangle.on.rectangle",
            Control::Background => "tray.and.arrow.down",
            Control::Zoom => "arrow.up.left.and.arrow.down.right",
            Control::Screenshot => "camera.viewfinder",
            Control::Record => "record.circle",
            Control::Close => "xmark",
        }
    }
    /// The id the header's button and its menu item go by (`header_buttons`, `/panemenu`).
    pub fn id(self) -> &'static str {
        match self {
            Control::SplitRight => "split-right",
            Control::SplitDown => "split-down",
            other => other.name(),
        }
    }
    /// The header level at which a narrow header stops drawing this control.
    pub fn drop_level(self) -> u8 {
        match self {
            Control::Info | Control::Reload | Control::Pop | Control::Background | Control::Screenshot | Control::Record => 1,
            Control::SplitRight | Control::SplitDown | Control::Duplicate | Control::Pin => 3,
            Control::Zoom => 4,
            Control::Close => u8::MAX,
        }
    }
    /// Whether panes of `kind` (a kind name, `unknown` for one this client does not know) have it.
    pub fn applies(self, kind: &str) -> bool {
        match self {
            Control::Info | Control::SplitRight | Control::SplitDown | Control::Duplicate => !opaque(kind),
            Control::Reload => !matches!(kind, "empty" | "unknown"),
            // Only a pane that shows a web page has one to keep.
            Control::Pin => matches!(kind, "web" | "browser" | "plugin"),
            Control::Pop | Control::Background | Control::Zoom | Control::Screenshot | Control::Record | Control::Close => true,
        }
    }
}

/// The levels a header can fall to: 0 draws every control, 4 only the menu and Close.
pub const LEVELS: std::ops::RangeInclusive<u8> = 0..=4;

/// The pane kinds this client knows.
const KINDS: [&str; 8] = ["plugin", "terminal", "agent", "web", "browser", "files", "empty", "settings"];

/// The name a pane kind goes by: one of the known kinds, else `unknown`.
pub fn kind_name(kind: &str) -> &str {
    KINDS.into_iter().find(|k| *k == kind).unwrap_or("unknown")
}

/// A kind whose panes offer no split, duplicate, info or kind change: one this client does not
/// know, and a plugin's.
pub fn opaque(kind: &str) -> bool {
    matches!(kind, "unknown" | "plugin" | "script")
}

/// `kind_name` of `leaf`, a plugin pane that runs a script and shows no page reading `script`.
pub fn leaf_kind(leaf: &crate::layout::Leaf) -> &str {
    if leaf.kind == "plugin" && leaf.page.is_none() { "script" } else { kind_name(&leaf.kind) }
}

/// Where a control is offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Bar,
    Menu,
    Off,
}

impl Placement {
    pub const ALL: [Placement; 3] = [Placement::Bar, Placement::Menu, Placement::Off];
    pub fn name(self) -> &'static str {
        match self {
            Placement::Bar => "bar",
            Placement::Menu => "menu",
            Placement::Off => "off",
        }
    }
    pub fn named(name: &str) -> Option<Placement> {
        Placement::ALL.into_iter().find(|p| p.name() == name)
    }
    pub fn title(self) -> &'static str {
        match self {
            Placement::Bar => "Top bar",
            Placement::Menu => "⋯ menu",
            Placement::Off => "Hidden",
        }
    }
}

/// The choices, one for every kind of pane; a control with no choice is where
/// `Control::default_placement` puts it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// Placement by control name.
    pub choices: BTreeMap<String, Placement>,
}

impl Layout {
    pub fn placement(&self, control: Control) -> Placement {
        self.choices.get(control.name()).copied().unwrap_or_else(|| control.default_placement())
    }
    pub fn set(&mut self, control: Control, placement: Placement) {
        if placement == control.default_placement() {
            self.choices.remove(control.name());
        } else {
            self.choices.insert(control.name().to_owned(), placement);
        }
    }
    pub fn reset(&mut self) {
        self.choices.clear();
    }
    /// Drawn as an icon in a header of `level` over a pane of `kind`.
    pub fn in_bar(&self, control: Control, kind: &str, level: u8) -> bool {
        control.applies(kind) && self.placement(control) == Placement::Bar && level < control.drop_level()
    }
    /// Offered in the ⋯ menu of a header of `level`: chosen for the menu, or dropped from the bar.
    pub fn in_menu(&self, control: Control, kind: &str, level: u8) -> bool {
        control.applies(kind)
            && match self.placement(control) {
                Placement::Menu => true,
                Placement::Bar => level >= control.drop_level(),
                Placement::Off => false,
            }
    }
    pub fn is_off(&self, control: Control) -> bool {
        self.placement(control) == Placement::Off
    }
    /// The controls a header of `level` draws, in their order. `pinned` is drawn whatever its
    /// placement or the header's width (a popped pane's way back into the grid).
    pub fn bar(&self, kind: &str, level: u8, pinned: Option<Control>) -> Vec<Control> {
        Control::BAR.into_iter().filter(|c| Some(*c) == pinned || self.in_bar(*c, kind, level)).collect()
    }
    /// The first level whose buttons leave the title `title_min` points in a header with
    /// `room` points for the title and the buttons (ViewThatFits picks the first row that
    /// fits); the last level when none does. `buttons` is the width `n` buttons take.
    pub fn level(&self, kind: &str, room: f32, title_min: f32, pinned: Option<Control>, buttons: impl Fn(usize) -> f32) -> u8 {
        let count = |level: u8| Control::BAR.into_iter().filter(|c| Some(*c) == pinned || self.in_bar(*c, kind, level)).count();
        LEVELS.into_iter().find(|level| title_min + buttons(count(*level)) <= room).unwrap_or(*LEVELS.end())
    }
    /// The choices as the file holds them: `{"choices": {control: placement}}`.
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({ "choices": self.choices_json() })
    }
    pub fn choices_json(&self) -> serde_json::Value {
        serde_json::Value::Object(self.choices.iter().map(|(control, p)| (control.clone(), p.name().into())).collect())
    }
    /// Read what `json` wrote, keeping every entry that names a known control and placement.
    pub fn parse(text: &str) -> Layout {
        let mut layout = Layout::default();
        let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else { return layout };
        for (control, placement) in value["choices"].as_object().into_iter().flatten() {
            if let (Some(control), Some(placement)) = (Control::named(control), placement.as_str().and_then(Placement::named)) {
                layout.set(control, placement);
            }
        }
        layout
    }
}

impl crate::prefs::Pref for Layout {
    const FILE: &'static str = "header-layout.json";
    const WHAT: &'static str = "pane header layout";
    fn parse(text: &str) -> Option<Self> {
        Some(Layout::parse(text))
    }
    fn text(&self) -> String {
        self.json().to_string()
    }
}

pub type Store = crate::prefs::Store<Layout>;

#[cfg(test)]
mod tests {
    use super::*;

    fn width(n: usize) -> f32 {
        n as f32 * 18. + (n.saturating_sub(1)) as f32 * 2.
    }

    #[test]
    fn the_bar_holds_seven_controls_by_default_and_a_narrow_header_drops_them_in_turn() {
        let layout = Layout::default();
        let names = |level| layout.bar("agent", level, None).iter().map(|c| c.id()).collect::<Vec<_>>();
        assert_eq!(names(0), ["screenshot", "record", "split-right", "split-down", "duplicate", "zoom", "close"]);
        assert_eq!(names(1), ["split-right", "split-down", "duplicate", "zoom", "close"]);
        assert_eq!(names(3), ["zoom", "close"]);
        assert_eq!(names(4), ["close"]);
        assert_eq!(layout.level("agent", 64. + width(7), 64., None, width), 0);
        assert_eq!(layout.level("agent", 64. + width(7) - 1., 64., None, width), 1);
        assert_eq!(layout.level("agent", 64. + width(5) - 1., 64., None, width), 3);
        assert_eq!(layout.level("agent", 10., 64., None, width), 4);
        // A pinned control is drawn at every level and counts toward the width.
        assert_eq!(layout.bar("agent", 4, Some(Control::Pop)).iter().map(|c| c.id()).collect::<Vec<_>>(), ["pop", "close"]);
        assert_eq!(layout.level("agent", 64. + width(7), 64., Some(Control::Pop), width), 1);
        // Every other control is in the ⋯ menu until the person moves it.
        for control in [Control::Info, Control::Pop, Control::Background] {
            assert_eq!(layout.placement(control), Placement::Menu, "{control:?}");
        }
        assert!(layout.in_menu(Control::Duplicate, "agent", 3), "a narrow header offers duplicate in the menu");
    }

    #[test]
    fn only_a_pane_that_shows_a_web_page_offers_the_pin() {
        let layout = Layout::default();
        for kind in ["web", "browser", "plugin"] {
            assert!(layout.in_bar(Control::Pin, kind, 0) && layout.in_menu(Control::Pin, kind, 3), "{kind}");
        }
        for kind in ["terminal", "agent", "files", "empty", "unknown"] {
            assert!(!layout.in_bar(Control::Pin, kind, 0) && !layout.in_menu(Control::Pin, kind, 3), "{kind}");
        }
        assert!(!Control::SplitRight.applies("plugin") && !Control::Info.applies("plugin"));
    }

    #[test]
    fn every_pane_but_an_empty_or_unknown_one_can_reload_from_the_menu() {
        let layout = Layout::default();
        for kind in ["plugin", "script", "terminal", "agent", "web", "browser", "files", "settings"] {
            assert!(layout.in_menu(Control::Reload, kind, 0) && !layout.in_bar(Control::Reload, kind, 0), "{kind}");
        }
        for kind in ["empty", "unknown"] {
            assert!(!Control::Reload.applies(kind), "{kind}");
        }
        assert!(!Control::Pin.applies("script") && !Control::SplitRight.applies("script"));
    }

    #[test]
    fn one_choice_holds_for_every_kind_and_off_is_in_neither() {
        let mut layout = Layout::default();
        layout.set(Control::Pop, Placement::Bar);
        for kind in ["terminal", "agent", "web", "browser", "files", "empty", "unknown"] {
            assert!(layout.in_bar(Control::Pop, kind, 0) && !layout.in_menu(Control::Pop, kind, 0), "{kind}");
            assert!(layout.in_menu(Control::Pop, kind, 1), "{kind}");
        }
        layout.set(Control::Zoom, Placement::Menu);
        layout.set(Control::Info, Placement::Off);
        assert!(!layout.in_bar(Control::Zoom, "terminal", 0) && layout.in_menu(Control::Zoom, "agent", 0));
        assert!(!layout.in_bar(Control::Info, "terminal", 0) && !layout.in_menu(Control::Info, "files", 4) && layout.is_off(Control::Info));
        // Choosing a control's default removes the choice; reset removes them all.
        layout.set(Control::Zoom, Placement::Bar);
        assert_eq!(layout.choices.len(), 2);
        layout.reset();
        assert!(layout.choices.is_empty());
    }

    #[test]
    fn the_layout_reads_back_what_it_wrote_and_a_per_kind_file_reads_as_defaults() {
        let mut layout = Layout::default();
        layout.set(Control::SplitDown, Placement::Off);
        layout.set(Control::Pop, Placement::Bar);
        let text = layout.json().to_string();
        assert_eq!(text, r#"{"choices":{"pop":"bar","splitDown":"off"}}"#);
        assert_eq!(Layout::parse(&text), layout);
        let read = Layout::parse(r#"{"choices":{"splitDown":"off","teleport":"menu","zoom":"sideways"}}"#);
        assert_eq!(read.choices.len(), 1);
        // The per-kind shape an earlier client wrote is not read.
        assert_eq!(Layout::parse(r#"{"choices":{"agent":{"conversations":"bar","zoom":"menu"},"web":{"splitDown":"off"}}}"#), Layout::default());
        assert_eq!(Layout::parse("not json"), Layout::default());
        assert_eq!(kind_name("agent"), "agent");
        assert_eq!(kind_name("future-kind"), "unknown");
        assert!(!Control::SplitRight.applies("unknown") && Control::Close.applies("unknown"));
    }
}
