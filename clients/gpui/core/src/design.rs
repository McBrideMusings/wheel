//! Wheel's design language, Slate (DESIGN.md › Direction): the one set of tokens the Mac app, the
//! iPhone app and the headless Linux shots draw their own chrome and shared rows with. Plugin pages
//! keep their own look (ADR-0038).
//!
//! Colours are Radix Colors' 12-step scales (MIT, https://www.radix-ui.com/colors), where each step
//! has one job: 1–2 backgrounds, 3–5 a control at rest, hovered and pressed, 6–8 borders, 9–10 solid
//! fills, 11–12 text. A role names the step it takes in each theme; a view names a role, never a value.

/// Radix Colors 3.0 scales, step 1 first, as 0xRRGGBB.
pub mod radix {
    pub const SLATE: [u32; 12] = [0xfcfcfd, 0xf9f9fb, 0xf0f0f3, 0xe8e8ec, 0xe0e1e6, 0xd9d9e0, 0xcdced6, 0xb9bbc6, 0x8b8d98, 0x80838d, 0x60646c, 0x1c2024];
    pub const SLATE_DARK: [u32; 12] = [0x111113, 0x18191b, 0x212225, 0x272a2d, 0x2e3135, 0x363a3f, 0x43484e, 0x5a6169, 0x696e77, 0x777b84, 0xb0b4ba, 0xedeef0];
    pub const BLUE: [u32; 12] = [0xfbfdff, 0xf4faff, 0xe6f4fe, 0xd5efff, 0xc2e5ff, 0xacd8fc, 0x8ec8f6, 0x5eb1ef, 0x0090ff, 0x0588f0, 0x0d74ce, 0x113264];
    pub const BLUE_DARK: [u32; 12] = [0x0d1520, 0x111927, 0x0d2847, 0x003362, 0x004074, 0x104d87, 0x205d9e, 0x2870bd, 0x0090ff, 0x3b9eff, 0x70b8ff, 0xc2e6ff];
    pub const AMBER: [u32; 12] = [0xfefdfb, 0xfefbe9, 0xfff7c2, 0xffee9c, 0xfbe577, 0xf3d673, 0xe9c162, 0xe2a336, 0xffc53d, 0xffba18, 0xab6400, 0x4f3422];
    pub const AMBER_DARK: [u32; 12] = [0x16120c, 0x1d180f, 0x302008, 0x3f2700, 0x4d3000, 0x5c3d05, 0x714f19, 0x8f6424, 0xffc53d, 0xffd60a, 0xffca16, 0xffe7b3];
    pub const GREEN: [u32; 12] = [0xfbfefc, 0xf4fbf6, 0xe6f6eb, 0xd6f1df, 0xc4e8d1, 0xadddc0, 0x8eceaa, 0x5bb98b, 0x30a46c, 0x2b9a66, 0x218358, 0x193b2d];
    pub const GREEN_DARK: [u32; 12] = [0x0e1512, 0x121b17, 0x132d21, 0x113b29, 0x174933, 0x20573e, 0x28684a, 0x2f7c57, 0x30a46c, 0x33b074, 0x3dd68c, 0xb1f1cb];
    pub const RED: [u32; 12] = [0xfffcfc, 0xfff7f7, 0xfeebec, 0xffdbdc, 0xffcdce, 0xfdbdbe, 0xf4a9aa, 0xeb8e90, 0xe5484d, 0xdc3e42, 0xce2c31, 0x641723];
    pub const RED_DARK: [u32; 12] = [0x191111, 0x201314, 0x3b1219, 0x500f1c, 0x611623, 0x72232d, 0x8c333a, 0xb54548, 0xe5484d, 0xec5d5e, 0xff9592, 0xffd1d9];
}

/// Step `n` (1–12, Radix's own numbering) of `scale`.
const fn step(scale: &[u32; 12], n: usize) -> u32 {
    scale[n - 1]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Dark,
    Light,
}

/// Every colour role, as 0xRRGGBB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// The window's ground: the title row, the gaps between panes, the bottom row.
    pub ground: u32,
    /// A pane's and a list's background.
    pub pane: u32,
    /// Cards, the composer, sheets, a menu.
    pub surface: u32,
    /// A secondary button or field at rest.
    pub control: u32,
    pub hover: u32,
    pub pressed: u32,
    /// The selected row (tree, palette, slash menu) and its text.
    pub selected: u32,
    pub selected_text: u32,
    /// Dividers and a pane's border.
    pub line_subtle: u32,
    /// A control's border.
    pub line: u32,
    /// The focused pane's border.
    pub line_strong: u32,
    pub text: u32,
    /// Secondary text: subtitles, tool rows, times and counts.
    pub text_2: u32,
    /// Placeholders, chevrons and disabled text only; never text a person must read.
    pub text_3: u32,
    /// The primary button's fill and the text on it.
    pub accent: u32,
    pub accent_hover: u32,
    pub accent_pressed: u32,
    pub on_accent: u32,
    /// Links and accent text on a background (the light theme takes the accent's hover fill, which
    /// passes 4.5:1 on the ground where step 11 gives 4.19).
    pub accent_text: u32,
    /// The keyboard focus ring.
    pub focus: u32,
    /// The person's message bubble.
    pub message: u32,
    /// Inline code: text, fill and border.
    pub code_chip_text: u32,
    pub code_chip_bg: u32,
    pub code_chip_border: u32,
    /// Needs you: the dot, its text, and the border of a waiting request's card.
    pub warn: u32,
    pub warn_text: u32,
    pub warn_line: u32,
    /// Done and added lines.
    pub ok: u32,
    pub ok_text: u32,
    /// Destructive: the danger button's fill and states, error text, an error banner's fill and border.
    pub danger: u32,
    pub danger_hover: u32,
    pub danger_pressed: u32,
    pub on_danger: u32,
    pub danger_text: u32,
    pub danger_soft: u32,
    pub danger_line: u32,
}

/// The accent and danger fills take step 11 of the light scale in both themes, darkened 10% and 20%
/// for hover and press, so white text on them stays above 4.5:1 (step 9 gives 3.3:1).
const ACCENT_FILL: [u32; 3] = [0x0d74ce, 0x0c68b9, 0x0a5da5];
const DANGER_FILL: [u32; 3] = [0xce2c31, 0xb9282c, 0xa52327];

/// Amber and green step 11, darkened 10%: the light theme's warn and ok text, so they pass 4.5:1 on
/// the ground (step 11 itself gives 4.05 and 4.15).
const TEXT_ON_LIGHT: [u32; 2] = [0x9a5a00, 0x1e764f];

pub const DARK: Palette = {
    use radix::{AMBER_DARK as A, BLUE_DARK as B, GREEN_DARK as G, RED_DARK as R, SLATE_DARK as S};
    Palette {
        ground: step(&S, 1),
        pane: step(&S, 2),
        surface: step(&S, 3),
        control: step(&S, 3),
        hover: step(&S, 4),
        pressed: step(&S, 5),
        selected: step(&B, 3),
        selected_text: step(&B, 12),
        line_subtle: step(&S, 5),
        line: step(&S, 6),
        line_strong: step(&S, 9),
        text: step(&S, 12),
        text_2: step(&S, 11),
        text_3: step(&S, 10),
        accent: ACCENT_FILL[0],
        accent_hover: ACCENT_FILL[1],
        accent_pressed: ACCENT_FILL[2],
        on_accent: 0xffffff,
        accent_text: step(&B, 11),
        focus: step(&B, 10),
        message: step(&B, 3),
        code_chip_text: step(&B, 11),
        code_chip_bg: step(&B, 3),
        code_chip_border: step(&B, 6),
        warn: step(&A, 9),
        warn_text: step(&A, 11),
        warn_line: step(&A, 6),
        ok: step(&G, 9),
        ok_text: step(&G, 11),
        danger: DANGER_FILL[0],
        danger_hover: DANGER_FILL[1],
        danger_pressed: DANGER_FILL[2],
        on_danger: 0xffffff,
        danger_text: step(&R, 11),
        danger_soft: step(&R, 3),
        danger_line: step(&R, 5),
    }
};

pub const LIGHT: Palette = {
    use radix::{AMBER as A, BLUE as B, GREEN as G, RED as R, SLATE as S};
    Palette {
        ground: step(&S, 3),
        pane: step(&S, 1),
        surface: step(&S, 2),
        control: step(&S, 3),
        hover: step(&S, 4),
        pressed: step(&S, 5),
        selected: step(&B, 3),
        selected_text: step(&B, 12),
        line_subtle: step(&S, 5),
        line: step(&S, 6),
        line_strong: step(&S, 9),
        text: step(&S, 12),
        text_2: step(&S, 11),
        text_3: step(&S, 10),
        accent: ACCENT_FILL[0],
        accent_hover: ACCENT_FILL[1],
        accent_pressed: ACCENT_FILL[2],
        on_accent: 0xffffff,
        accent_text: ACCENT_FILL[1],
        focus: step(&B, 11),
        message: step(&B, 3),
        code_chip_text: ACCENT_FILL[1],
        code_chip_bg: step(&B, 3),
        code_chip_border: step(&B, 6),
        warn: step(&A, 9),
        warn_text: TEXT_ON_LIGHT[0],
        warn_line: step(&A, 6),
        ok: step(&G, 9),
        ok_text: TEXT_ON_LIGHT[1],
        danger: DANGER_FILL[0],
        danger_hover: DANGER_FILL[1],
        danger_pressed: DANGER_FILL[2],
        on_danger: 0xffffff,
        danger_text: step(&R, 11),
        danger_soft: step(&R, 3),
        danger_line: step(&R, 5),
    }
};

pub const fn palette(theme: Theme) -> &'static Palette {
    match theme {
        Theme::Dark => &DARK,
        Theme::Light => &LIGHT,
    }
}

/// The scrim behind a modal, and the one shadow a floating thing (menu, toast, sheet) casts, as
/// 0xRRGGBBAA, by theme.
pub const fn scrim(theme: Theme) -> u32 {
    match theme {
        Theme::Dark => 0x000000a0,
        Theme::Light => 0x00000066,
    }
}
pub const fn shadow(theme: Theme) -> u32 {
    match theme {
        Theme::Dark => 0x000000aa,
        Theme::Light => 0x00000022,
    }
}
/// The shadow's blur and its drop, in points.
pub const SHADOW_BLUR: f32 = 30.;
pub const SHADOW_Y: f32 = 10.;

/// The sans and mono families. Both are under the SIL Open Font License, so every client ships them.
pub const FONT_SANS: &str = "Inter";
pub const FONT_MONO: &str = "JetBrains Mono";

/// One type role: size and line height in points, and weight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font {
    pub size: f32,
    pub line: f32,
    pub weight: u16,
}

const fn font(size: f32, line: f32, weight: u16) -> Font {
    Font { size, line, weight }
}

/// The type roles of one density.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeScale {
    pub caption: Font,
    pub small: Font,
    pub body: Font,
    pub title: Font,
    pub heading: Font,
    pub display: Font,
    pub mono: Font,
}

/// Sizes that change with how the person points: a pointer (desktop) or a finger (phone). A client
/// picks one by its input, never by the platform's name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Density {
    pub kind: DensityKind,
    pub control: f32,
    pub row: f32,
    pub icon: f32,
    /// The smallest a tap or click target is, whatever its drawing's size.
    pub min_target: f32,
    pub text: TypeScale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DensityKind {
    Pointer,
    Touch,
}

pub const POINTER: Density = Density {
    kind: DensityKind::Pointer,
    control: 28.,
    row: 28.,
    icon: 16.,
    min_target: 22.,
    text: TypeScale {
        caption: font(11., 16., 400),
        small: font(12.5, 18., 400),
        body: font(13.5, 22., 400),
        title: font(15., 22., 600),
        heading: font(18., 26., 600),
        display: font(22., 30., 600),
        mono: font(12., 18., 400),
    },
};

pub const TOUCH: Density = Density {
    kind: DensityKind::Touch,
    control: 44.,
    row: 52.,
    icon: 20.,
    min_target: 44.,
    text: TypeScale {
        caption: font(12., 16., 400),
        small: font(14., 20., 400),
        body: font(16., 24., 400),
        title: font(17., 24., 600),
        heading: font(20., 28., 600),
        display: font(28., 34., 600),
        mono: font(13., 20., 400),
    },
};

/// Spacing steps on a 4-point base (2 is for hairline gaps only).
pub const SPACE: [f32; 9] = [2., 4., 6., 8., 12., 16., 20., 24., 32.];

/// Corner radii, in points.
pub mod radius {
    pub const XS: f32 = 4.;
    /// Pane and tab tiles.
    pub const TILE: f32 = 4.;
    /// Buttons, fields, rows, menu items.
    pub const CONTROL: f32 = 6.;
    /// A home row's 32-point tile on the phone.
    pub const TILE_LARGE: f32 = 8.;
    /// Cards, code blocks, a request's card, a toast, a menu.
    pub const CARD: f32 = 10.;
    pub const PANE: f32 = 10.;
    pub const COMPOSER: f32 = 12.;
    pub const WINDOW: f32 = 12.;
    /// A grouped list's box on the phone.
    pub const GROUP: f32 = 14.;
    /// A sheet's top corners.
    pub const SHEET: f32 = 16.;
    /// Chips and round buttons: half their height.
    pub const PILL: f32 = 999.;
}

/// Durations in milliseconds and the curves, as cubic Bézier control points. Reduce Motion keeps
/// fades and drops movement.
pub mod motion {
    /// Hover and press.
    pub const FAST: u32 = 100;
    /// Fades.
    pub const BASE: u32 = 150;
    /// Panels, sheets and toasts.
    pub const SLOW: u32 = 220;
    /// Things arriving.
    pub const EASE_OUT: [f32; 4] = [0.2, 0., 0., 1.];
    /// Things leaving.
    pub const EASE_IN: [f32; 4] = [0.4, 0., 1., 1.];
}

/// WCAG 2's contrast ratio between two 0xRRGGBB colours.
pub fn contrast(a: u32, b: u32) -> f32 {
    fn luminance(c: u32) -> f32 {
        let channel = |shift: u32| {
            let v = ((c >> shift) & 255) as f32 / 255.;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_a_person_reads_passes_aa_on_every_background_in_both_themes() {
        for p in [&DARK, &LIGHT] {
            for bg in [p.pane, p.surface, p.ground] {
                for (name, fg) in [("text", p.text), ("text_2", p.text_2), ("accent_text", p.accent_text), ("warn_text", p.warn_text), ("ok_text", p.ok_text), ("danger_text", p.danger_text)] {
                    assert!(contrast(fg, bg) >= 4.5, "{name} {fg:06x} on {bg:06x}: {}", contrast(fg, bg));
                }
            }
            assert!(contrast(p.selected_text, p.selected) >= 4.5);
            assert!(contrast(p.code_chip_text, p.code_chip_bg) >= 4.5);
        }
    }

    #[test]
    fn labels_on_fills_pass_aa_at_rest_hover_and_press() {
        for p in [&DARK, &LIGHT] {
            for fill in [p.accent, p.accent_hover, p.accent_pressed] {
                assert!(contrast(p.on_accent, fill) >= 4.5, "{fill:06x}");
            }
            for fill in [p.danger, p.danger_hover, p.danger_pressed] {
                assert!(contrast(p.on_danger, fill) >= 4.5, "{fill:06x}");
            }
        }
    }

    #[test]
    fn focus_and_the_focused_pane_border_pass_the_3_to_1_of_a_control() {
        for p in [&DARK, &LIGHT] {
            assert!(contrast(p.focus, p.ground) >= 3. && contrast(p.focus, p.pane) >= 3.);
            assert!(contrast(p.line_strong, p.pane) >= 3., "{}", contrast(p.line_strong, p.pane));
            // Placeholders are exempt from AA, but stay legible.
            assert!(contrast(p.text_3, p.pane) >= 3.);
        }
    }

    #[test]
    fn control_states_step_away_from_rest_in_order() {
        for p in [&DARK, &LIGHT] {
            assert!(p.control != p.hover && p.hover != p.pressed);
            assert!(contrast(p.pressed, p.pane) > contrast(p.hover, p.pane));
        }
    }

    #[test]
    fn a_touch_target_is_at_least_44_points() {
        assert!(TOUCH.min_target >= 44. && TOUCH.control >= 44.);
        assert!(TOUCH.text.body.size >= 16.);
    }
}
