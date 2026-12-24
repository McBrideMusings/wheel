//! The Racks style's design tokens for the Mac (docs/racks-redesign/HANDOFF.md §3 and §7.4): the
//! colours shared with the iPhone set (`Racks.Tone` in WheelUI), under the same names and values,
//! plus the desktop tokens. A Racks view names one of these, never a raw value.

/// `(HANDOFF.md name, sRGB value)` for every colour token; the constants below read from it.
pub const TONES: &[(&str, u32)] = &[
    ("bg.list", 0x0A0D12),
    ("bg.pane", 0x0E111A),
    ("bg.overview", 0x000000),
    ("surface.card", 0x1E2025),
    ("surface.control", 0x1A1D23),
    ("surface.bar", 0x16191E),
    ("surface.raised", 0x2A2D33),
    ("surface.selected", 0x2E3138),
    ("surface.sheet", 0x14171D),
    ("surface.code", 0x151820),
    ("surface.output", 0x0B0D12),
    ("line.hairline", 0x23262C),
    ("line.divider", 0x2E3137),
    ("line.separator", 0x181B21),
    ("text.primary", 0xF2F3F5),
    ("text.secondary", 0x8E9199),
    ("text.tertiary", 0x6E727A),
    ("text.code", 0xC9CCD1),
    ("text.reply", 0xC4C5C7),
    ("text.strong", 0xFFFFFF),
    ("accent", 0x3B82F6),
    ("select.navy", 0x1B2B47),
    ("codeChip.text", 0x7FB2FF),
    ("codeChip.bg", 0x16203A),
    ("codeChip.border", 0x233258),
    ("status.needsYou", 0xFF9F0A),
    ("status.working", 0x3B82F6),
    ("status.done", 0x4ADE80),
    ("status.stopped", 0xFF6961),
    ("status.blocked", 0xFFD60A),
    ("status.endVoice", 0xEF5350),
    ("permission.border", 0x4A3412),
    ("syntax.keyword", 0xFC5FA3),
    ("syntax.type", 0x5DD8FF),
    ("syntax.string", 0xFC6A5D),
    ("syntax.comment", 0x6C7986),
    ("syntax.number", 0xD0BF69),
    ("syntax.property", 0xA167E6),
    // Desktop (§7.4)
    ("window.bg", 0x0B0E13),
    ("pane.bg", 0x0D1015),
    ("pane.border", 0x1C1F25),
    ("pane.borderFocused", 0x2A3245),
    ("pane.chromeIcon", 0x4A4E57),
    ("titlebar.hostPill", 0x15181E),
    ("titlebar.sessionPill", 0x23262C),
    ("titlebar.button", 0x1A1D23),
    ("menu.border", 0x33363D),
    ("menu.selected", 0x2F62D0),
];

/// A colour token's value by its HANDOFF.md name.
pub const fn tone(name: &str) -> u32 {
    let mut i = 0;
    while i < TONES.len() {
        if str_eq(TONES[i].0, name) {
            return TONES[i].1;
        }
        i += 1;
    }
    panic!("no Racks tone by that name")
}

const fn str_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

pub const BG_LIST: u32 = tone("bg.list");
pub const BG_PANE: u32 = tone("bg.pane");
pub const BG_OVERVIEW: u32 = tone("bg.overview");
pub const SURFACE_CARD: u32 = tone("surface.card");
pub const SURFACE_CONTROL: u32 = tone("surface.control");
pub const SURFACE_BAR: u32 = tone("surface.bar");
pub const SURFACE_RAISED: u32 = tone("surface.raised");
pub const SURFACE_SELECTED: u32 = tone("surface.selected");
pub const SURFACE_SHEET: u32 = tone("surface.sheet");
pub const SURFACE_CODE: u32 = tone("surface.code");
pub const SURFACE_OUTPUT: u32 = tone("surface.output");
pub const LINE_HAIRLINE: u32 = tone("line.hairline");
pub const LINE_DIVIDER: u32 = tone("line.divider");
pub const LINE_SEPARATOR: u32 = tone("line.separator");
pub const TEXT_PRIMARY: u32 = tone("text.primary");
pub const TEXT_SECONDARY: u32 = tone("text.secondary");
pub const TEXT_TERTIARY: u32 = tone("text.tertiary");
pub const TEXT_CODE: u32 = tone("text.code");
pub const TEXT_REPLY: u32 = tone("text.reply");
pub const TEXT_STRONG: u32 = tone("text.strong");
pub const ACCENT: u32 = tone("accent");
pub const SELECT_NAVY: u32 = tone("select.navy");
pub const CODE_CHIP_TEXT: u32 = tone("codeChip.text");
pub const CODE_CHIP_BG: u32 = tone("codeChip.bg");
pub const CODE_CHIP_BORDER: u32 = tone("codeChip.border");
pub const NEEDS_YOU: u32 = tone("status.needsYou");
pub const WORKING: u32 = tone("status.working");
pub const DONE: u32 = tone("status.done");
pub const STOPPED: u32 = tone("status.stopped");
/// A machine that cannot be opened until it is updated.
pub const BLOCKED: u32 = tone("status.blocked");
pub const END_VOICE: u32 = tone("status.endVoice");
pub const PERMISSION_BORDER: u32 = tone("permission.border");
pub const SYNTAX_KEYWORD: u32 = tone("syntax.keyword");
pub const SYNTAX_TYPE: u32 = tone("syntax.type");
pub const SYNTAX_STRING: u32 = tone("syntax.string");
pub const SYNTAX_COMMENT: u32 = tone("syntax.comment");
pub const SYNTAX_NUMBER: u32 = tone("syntax.number");
pub const SYNTAX_PROPERTY: u32 = tone("syntax.property");
pub const WINDOW_BG: u32 = tone("window.bg");
pub const PANE_BG: u32 = tone("pane.bg");
pub const PANE_BORDER: u32 = tone("pane.border");
pub const PANE_BORDER_FOCUSED: u32 = tone("pane.borderFocused");
pub const PANE_CHROME_ICON: u32 = tone("pane.chromeIcon");
pub const TITLEBAR_HOST_PILL: u32 = tone("titlebar.hostPill");
pub const TITLEBAR_SESSION_PILL: u32 = tone("titlebar.sessionPill");
pub const TITLEBAR_BUTTON: u32 = tone("titlebar.button");
pub const MENU_BORDER: u32 = tone("menu.border");
pub const MENU_SELECTED: u32 = tone("menu.selected");

/// `menu.bg`: rgba(32,34,40,0.97), as `0xRRGGBBAA`.
pub const MENU_BG_RGBA: u32 = 0x202228F7;
/// Text and icons on an accent or status fill.
pub const ON_ACCENT: u32 = 0xFFFFFF;
/// The faint backing and edge behind a usage bar.
pub const BAR_BACKING_RGBA: u32 = 0xFFFFFF09;
pub const BAR_BACKING_BORDER: u32 = 0x1A1A1A;
/// The dim behind every modal and overlay, as `0xRRGGBBAA`.
pub const SCRIM_RGBA: u32 = 0x0000008C;
/// A card row's resting fill, below HOVER_RGBA so the hover still shows, as `0xRRGGBBAA`.
pub const REST_RGBA: u32 = 0xFFFFFF0A;
/// The hover wash on a row, as `0xRRGGBBAA`.
pub const HOVER_RGBA: u32 = 0xFFFFFF14;
/// A faint fill (progress tracks, the toast close button, a meter track), as `0xRRGGBBAA`.
pub const FILL_RGBA: u32 = 0xFFFFFF1A;
/// QR modules: black on white, so a phone camera can scan them.
pub const QR_DARK: u32 = 0x000000;
/// QR background: white, so a phone camera can scan the code.
pub const QR_LIGHT: u32 = 0xFFFFFF;
/// A failed attachment's background.
pub const DANGER_BG: u32 = 0x3A2424;
/// The drop-target wash over a pane being dragged onto, as `0xRRGGBBAA`.
pub const DROP_TARGET_RGBA: u32 = (ACCENT << 8) | 0x24;
/// The drop-target insertion bar, as `0xRRGGBBAA`.
pub const DROP_BAR_RGBA: u32 = (ACCENT << 8) | 0x99;
/// The hint text on an accent-filled button, as `0xRRGGBBAA`.
pub const ON_ACCENT_HINT_RGBA: u32 = 0xFFFFFFB3;
/// Chart series colours, in order.
pub const CHART_SERIES: [u32; 6] = [0x7FB89A, 0x6AA6D6, 0xD9A55B, 0xC47FB8, 0xD07A6A, 0x9A8FD6];
/// The square behind each Settings section's icon.
pub mod settings_tile {
    pub const GENERAL: u32 = 0x67788A;
    pub const INTERFACE: u32 = 0x426BAA;
    pub const AGENTS: u32 = 0x7654A8;
    pub const USAGE: u32 = 0x3F796E;
    pub const KEYS: u32 = 0x715A7B;
    pub const CHAT: u32 = 0x3B71A6;
    pub const TERMINAL: u32 = 0x4F7158;
    pub const ARTIFACTS: u32 = 0x996735;
    pub const GUIDANCE: u32 = 0x5E65A3;
    pub const PROJECT: u32 = 0x3D7795;
    pub const SPEECH: u32 = 0x88537A;
    pub const CONNECTIONS: u32 = 0x3F7A9A;
    pub const DEVICES: u32 = 0x467784;
    /// The icon on any of them.
    pub const ICON: u32 = 0xFFFFFF;
}
/// The floating chat / terminal button over a pane, and under the pointer, as `0xRRGGBBAA`.
pub const VIEW_SWITCH_RGBA: u32 = 0x00000099;
pub const VIEW_SWITCH_HOVER_RGBA: u32 = 0x000000CC;
/// The wash behind a sidebar row that needs the person or has stopped, as `0xRRGGBBAA`.
pub const NEEDS_YOU_ROW_RGBA: u32 = (NEEDS_YOU << 8) | 0x14;
pub const STOPPED_ROW_RGBA: u32 = (STOPPED << 8) | 0x14;
/// The floating pane pill's fill: surface.control at 88%, as `0xRRGGBBAA`.
pub const FLOATING_CONTROL_RGBA: u32 = (SURFACE_CONTROL << 8) | 0xE0;

/// Type sizes in points (§3 shared roles; the desktop chat body from §7.4).
pub mod size {
    pub const HOST_NAME: f32 = 19.;
    pub const HEADER_TITLE: f32 = 14.;
    pub const HEADER_SUBTITLE: f32 = 12.;
    pub const ROW_TITLE: f32 = 17.;
    pub const SECTION_HEADER: f32 = 15.;
    pub const TOOL_ROW: f32 = 16.;
    pub const CAPTION: f32 = 13.;
    pub const MONO_INLINE: f32 = 13.;
    pub const TERMINAL: f32 = 12.5;
    pub const TOOL_OUTPUT: f32 = 12.;
    pub const SHEET_TITLE: f32 = 18.;
    /// §7.4 gives 14.5–15.5 for the desktop chat body, line height 22–24.
    pub const DESKTOP_CHAT_BODY: f32 = 15.;
    pub const DESKTOP_CHAT_LINE: f32 = 23.;
}

/// Desktop geometry from §7.1 and §7.4.
pub mod desktop {
    pub const PANE_RADIUS: f32 = 10.;
    pub const PANE_GAP: f32 = 8.;
    pub const PANE_TITLE_LINE: f32 = 30.;
    pub const PANE_TILE: f32 = 16.;
    pub const TITLEBAR_BUTTON: f32 = 32.;
    pub const SIDEBAR_WIDTH: f32 = 280.;
    pub const SIDEBAR_ROW: f32 = 30.;
    pub const SIDEBAR_TILE: f32 = 20.;
    pub const MENU_RADIUS: f32 = 16.;
    pub const EYE_POPOVER_WIDTH: f32 = 380.;
}

/// Spacing and sizes from §3, as `(name in Racks.Space, points)`; the same names and values as the iPhone's.
pub const SPACE: &[(&str, f32)] = &[
    ("listSide", 16.), ("chatSide", 20.), ("bottomSide", 12.), ("cardPadding", 14.),
    ("gapSmall", 8.), ("gap", 10.), ("gapLarge", 12.),
    ("homeRow", 52.), ("toolRow", 36.), ("treeRow", 40.), ("tile", 34.), ("hitTarget", 44.),
];

/// Corner radii from §3, as `(name in Racks.Radius, points)`; capsules and round buttons use height / 2.
pub const RADIUS: &[(&str, f32)] = &[
    ("rowCard", 26.), ("composer", 26.), ("permissionCard", 24.), ("sheet", 34.),
    ("previewCard", 20.), ("chip", 16.), ("tile", 9.),
];

/// A spacing or radius token by its name.
pub fn points(table: &[(&str, f32)], name: &str) -> f32 {
    table.iter().find(|(n, _)| *n == name).map(|(_, v)| *v).unwrap_or_else(|| panic!("no Racks token {name}"))
}

/// What presses a control: a pointer, or a finger, whose buttons are taller (Apple's 44-point
/// touch target for a card's answers, WheelUI's 40-point composer buttons). The permission card
/// also puts a finger's lasting allowances behind a •••, so a mis-tap on Allow never grants a rule
/// that lasts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hands {
    Pointer,
    Touch,
}

impl Hands {
    /// A permission card's button.
    pub fn card_button(self) -> f32 {
        match self {
            Hands::Pointer => crate::perms::BUTTON,
            Hands::Touch => crate::perms::TOUCH_BUTTON,
        }
    }
    /// The least height of a press target: a pointer's row, a finger's (Racks.Space.hitTarget).
    pub fn hit(self) -> f32 {
        match self {
            Hands::Pointer => 28.,
            Hands::Touch => 44.,
        }
    }
    /// A composer's round button and the controls in its row.
    pub fn composer_button(self) -> f32 {
        match self {
            Hands::Pointer => 32.,
            Hands::Touch => 40.,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Every `#RRGGBB` HANDOFF.md names for a token: table rows (`| \`a\` / \`.b\` | \`#..\` / \`#..\` |`,
    /// a leading `.` taking the first name's prefix) and the Syntax line.
    fn handoff() -> HashMap<String, u32> {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docs/racks-redesign/HANDOFF.md");
        let text = std::fs::read_to_string(path).expect("HANDOFF.md");
        let mut out = HashMap::new();
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("Syntax (editor): ") {
                for part in rest.trim_end_matches('.').split(", ") {
                    let (name, hex) = part.split_once(" `#").unwrap();
                    out.insert(format!("syntax.{name}"), u32::from_str_radix(&hex[..6], 16).unwrap());
                }
                continue;
            }
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            if cells.len() < 4 || !cells[1].starts_with('`') {
                continue;
            }
            let names: Vec<&str> = cells[1].split(" / ").map(|n| n.trim_matches('`')).collect();
            let values: Vec<&str> = cells[2].split(" / ").map(|v| v.trim_matches('`')).collect();
            if names.len() != values.len() || !values.iter().all(|v| v.len() == 7 && v.starts_with('#')) {
                continue;
            }
            let head = names[0].rsplit_once('.').map(|(h, _)| h).unwrap_or(names[0]);
            for (name, value) in names.iter().zip(&values) {
                let name = if name.starts_with('.') { format!("{head}{name}") } else { name.to_string() };
                out.insert(name, u32::from_str_radix(&value[1..], 16).unwrap());
            }
        }
        out
    }

    #[test]
    fn every_handoff_colour_is_a_token_with_its_value() {
        let handoff = handoff();
        assert!(handoff.contains_key("window.bg") && handoff.contains_key("pane.borderFocused"), "§7.4 rows parsed");
        assert!(handoff.contains_key("codeChip.border") && handoff.contains_key("syntax.property"), "§3 rows parsed");
        let tokens: HashMap<&str, u32> = TONES.iter().copied().collect();
        for (name, hex) in &handoff {
            assert_eq!(tokens.get(name.as_str()), Some(hex), "{name}");
        }
    }

    #[test]
    fn shared_names_match_the_iphone_set() {
        let swift = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../apple/WheelUI/Sources/WheelUI/Racks.swift"
        ))
        .expect("Racks.swift");
        for (name, hex) in TONES.iter().filter(|(n, _)| swift.contains(&format!("\"{n}\""))) {
            let case = swift.split(&format!("= \"{name}\"")).next().unwrap().rsplit("case ").next().unwrap();
            let case = case.rsplit(", ").next().unwrap().trim();
            let needle = format!(".{case}");
            let line = swift.lines().find(|l| l.contains(&needle) && l.contains("0x")).unwrap_or_else(|| panic!("{name}: no value for {case}"));
            let value = u32::from_str_radix(line.rsplit("0x").next().unwrap().trim(), 16).unwrap();
            assert_eq!(value, *hex, "{name} differs between the Mac and the iPhone");
        }
    }

    #[test]
    fn desktop_chat_body_is_in_the_handoff_range() {
        assert!((14.5..=15.5).contains(&size::DESKTOP_CHAT_BODY));
        assert!((22.0..=24.0).contains(&size::DESKTOP_CHAT_LINE));
    }

    #[test]
    fn floating_control_is_surface_control_at_88_percent() {
        assert_eq!(FLOATING_CONTROL_RGBA >> 8, SURFACE_CONTROL);
        assert_eq!((FLOATING_CONTROL_RGBA & 0xFF) as f32 / 255., 0.8784314);
    }

    /// `static let <name>: CGFloat = <value>` lines inside `public enum <section>` of Racks.swift.
    fn swift_points(section: &str) -> HashMap<String, f32> {
        let swift = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../apple/WheelUI/Sources/WheelUI/Racks.swift")).unwrap();
        let body = swift.split(&format!("public enum {section} {{")).nth(1).unwrap().split("\n    }").next().unwrap();
        body.lines()
            .filter_map(|l| l.trim().strip_prefix("public static let "))
            .map(|l| {
                let (name, value) = l.split_once(": CGFloat = ").unwrap();
                (name.to_string(), value.trim().parse().unwrap())
            })
            .collect()
    }

    #[test]
    fn spacing_and_radii_match_the_iphone_set() {
        for (section, table) in [("Space", SPACE), ("Radius", RADIUS)] {
            let swift = swift_points(section);
            assert_eq!(swift.len(), table.len(), "{section}: same set of names");
            for (name, value) in table {
                assert_eq!(swift.get(*name), Some(value), "{section}.{name}");
            }
        }
    }
}
