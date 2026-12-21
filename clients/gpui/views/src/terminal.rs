//! A terminal's grid painted by GPUI from the client's own model of the term (ADR-0056): the
//! backgrounds in runs, the text in segments, the cursor in its shape, and text an input method is
//! composing at the cursor. The Mac's terminal panes and the iPhone's terminal pages paint with it.
use gpui::{App, BorderStyle, Bounds, Font, Global, Hsla, Pixels, StrikethroughStyle, TextAlign, TextRun, UnderlineStyle, Window, fill, font, outline, point, px, size};
use wheel_gpui_core::terminal::{self as vt, CellMetrics, Frame, Look, PADDING_X, PADDING_Y, RgbColor};

/// The face the terminal draws with when a space names none: Ghostty's own, bundled.
pub const FONT: &str = "JetBrains Mono";

/// The four JetBrains Mono faces, added to the app's text system once at launch.
pub fn fonts() -> Vec<std::borrow::Cow<'static, [u8]>> {
    vec![
        std::borrow::Cow::Borrowed(include_bytes!("../../vendor/jetbrains-mono/JetBrainsMono-Regular.ttf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../../vendor/jetbrains-mono/JetBrainsMono-Bold.ttf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../../vendor/jetbrains-mono/JetBrainsMono-Italic.ttf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../../vendor/jetbrains-mono/JetBrainsMono-BoldItalic.ttf").as_slice()),
    ]
}

pub fn rgb_hsla(c: RgbColor) -> Hsla {
    gpui::Rgba { r: f32::from(c.r) / 255., g: f32::from(c.g) / 255., b: f32::from(c.b) / 255., a: 1. }.into()
}

/// The face a look names, else the bundled one.
pub fn family(look: &Look) -> String {
    if look.font_family.is_empty() { FONT.to_owned() } else { look.font_family.clone() }
}

/// The cell of `family` at `points`, as Ghostty measures it at the window's scale.
pub fn cell_for(window: &Window, family: &str, points: f64, line_height: f64) -> CellMetrics {
    let ts = window.text_system();
    let id = ts.resolve_font(&font(family.to_owned()));
    let scale = f64::from(window.scale_factor());
    let s = px(points as f32);
    let advance = ts.advance(id, s, 'm').map(|a| f64::from(f32::from(a.width))).unwrap_or(points * 0.6);
    let line = f64::from(f32::from(ts.ascent(id, s))) + f64::from(f32::from(ts.descent(id, s))).abs();
    CellMetrics::from_face(advance * scale, line * scale, scale, line_height)
}

/// How a grid paints beyond its frame.
pub struct Paint {
    pub family: String,
    pub points: f32,
    pub cell: CellMetrics,
    pub selection: Option<RgbColor>,
    /// The pane holds the keyboard: the cursor draws in its shape, else hollow.
    pub focused: bool,
    /// The blink's phase: false hides a focused cursor.
    pub blink_on: bool,
    /// Text an input method is composing, drawn at the cursor.
    pub marked: Option<String>,
    /// The background's corners: a screen drawn as a rounded card rounds its own fill.
    pub corner: f32,
}

/// The most characters a frame may draw for the first time. The text system rasterizes a glyph
/// on the main thread the first time any frame draws it (about 0.4 ms each), so a screen of
/// hundreds of new glyphs (CJK text, emoji, box drawing) drew in one frame of 100-500 ms; a
/// terminal draws the rest in the next frames instead.
pub const NEW_GLYPHS_PER_FRAME: usize = 32;

/// The characters this window's text system has drawn in a face, which it keeps rasterized.
#[derive(Default)]
struct Drawn(std::collections::HashSet<(String, u32, bool, bool, char)>);

impl Global for Drawn {}

/// What one frame has drawn for the first time so far, against `NEW_GLYPHS_PER_FRAME`.
#[derive(Default)]
struct Budget {
    new: usize,
}

impl Budget {
    /// Whether a segment holding `fresh` characters never drawn before may draw in this frame. The
    /// first segment with new characters always may, so a frame always makes progress.
    fn admits(&mut self, fresh: usize) -> bool {
        if fresh == 0 {
            return true;
        }
        if self.new > 0 && self.new + fresh > NEW_GLYPHS_PER_FRAME {
            return false;
        }
        self.new += fresh;
        true
    }
}

/// Paints `frame` into `bounds` and returns the cursor's cell, where an input method's window goes.
pub fn paint(bounds: Bounds<Pixels>, frame: &Frame, p: &Paint, window: &mut Window, cx: &mut App) -> Bounds<Pixels> {
    let (cw, ch) = (px(p.cell.width as f32), px(p.cell.height as f32));
    window.paint_quad(fill(bounds, rgb_hsla(frame.background)).corner_radii(px(p.corner)));
    let x0 = bounds.origin.x + px(PADDING_X as f32);
    let y0 = bounds.origin.y + px(PADDING_Y as f32);
    let face = |bold: bool, italic: bool| Font {
        weight: if bold { gpui::FontWeight::BOLD } else { gpui::FontWeight::NORMAL },
        style: if italic { gpui::FontStyle::Italic } else { gpui::FontStyle::Normal },
        ..font(p.family.clone())
    };
    let shape = |window: &mut Window, text: &str, colour: Hsla, s: &vt::Segment| {
        let run = TextRun {
            len: text.len(),
            font: face(s.bold, s.italic),
            color: colour,
            background_color: None,
            underline: s.underline.then_some(UnderlineStyle { thickness: px(1.), color: Some(colour), wavy: false }),
            strikethrough: s.strikethrough.then_some(StrikethroughStyle { thickness: px(1.), color: Some(colour) }),
        };
        window.text_system().shape_line(text.to_owned().into(), px(p.points), &[run], (!s.wide).then_some(cw))
    };
    let colour = |s: &vt::Segment| {
        let c = rgb_hsla(s.fg);
        if s.faint { c.opacity(0.5) } else { c }
    };
    let mut budget = Budget::default();
    let mut deferred = false;
    for (r, row) in frame.rows.iter().enumerate() {
        let y = y0 + ch * r as f32;
        let segments = vt::segments(row, frame.background, p.selection);
        // Backgrounds first, one quad per run of one colour.
        let mut run: Option<(u16, u16, RgbColor)> = None;
        for s in segments.iter().map(|s| (s.col, s.cells, s.bg)).chain(std::iter::once((u16::MAX, 0, None))) {
            match (run, s.2) {
                (Some((from, to, c)), Some(bg)) if to == s.0 && c == bg => run = Some((from, s.0 + s.1, c)),
                _ => {
                    if let Some((from, to, c)) = run.take() {
                        window.paint_quad(fill(Bounds { origin: point(x0 + cw * f32::from(from), y), size: size(cw * f32::from(to - from), ch) }, rgb_hsla(c)));
                    }
                    run = s.2.map(|bg| (s.0, s.0 + s.1, bg));
                }
            }
        }
        for s in &segments {
            if s.text.trim().is_empty() && !s.underline && !s.strikethrough {
                continue;
            }
            let key = |c: char| (p.family.clone(), p.points.to_bits(), s.bold, s.italic, c);
            let drawn = &cx.default_global::<Drawn>().0;
            let mut fresh: Vec<char> = s.text.chars().filter(|c| !c.is_whitespace() && !drawn.contains(&key(*c))).collect();
            fresh.sort_unstable();
            fresh.dedup();
            if !budget.admits(fresh.len()) {
                deferred = true;
                continue;
            }
            cx.default_global::<Drawn>().0.extend(fresh.into_iter().map(key));
            let line = shape(window, &s.text, colour(s), s);
            let _ = line.paint(point(x0 + cw * f32::from(s.col), y), ch, TextAlign::Left, None, window, cx);
        }
    }
    if deferred {
        window.request_animation_frame();
    }
    // The cursor last, over its cell.
    let cursor_colour = rgb_hsla(frame.cursor_color.unwrap_or(frame.foreground));
    let mut cursor_bounds = Bounds { origin: point(x0, y0), size: size(cw, ch) };
    if let Some((col, row)) = frame.cursor.at {
        let cells = frame.rows.get(usize::from(row)).and_then(|r| r.get(usize::from(col)));
        let wide = cells.is_some_and(|c| c.width == vt::Width::Wide);
        cursor_bounds = Bounds { origin: point(x0 + cw * f32::from(col), y0 + ch * f32::from(row)), size: size(if wide { cw * 2. } else { cw }, ch) };
        if frame.cursor.visible && p.marked.is_none() {
            use vt::CursorVisualStyle as V;
            match (p.focused, frame.cursor.shape) {
                (false, _) | (true, V::BlockHollow) => window.paint_quad(outline(cursor_bounds, cursor_colour, BorderStyle::Solid)),
                (true, _) if !p.blink_on => {}
                (true, V::Bar) => window.paint_quad(fill(Bounds { origin: cursor_bounds.origin, size: size(px(1.), ch) }, cursor_colour)),
                (true, V::Underline) => window.paint_quad(fill(Bounds { origin: point(cursor_bounds.origin.x, cursor_bounds.origin.y + ch - px(1.)), size: size(cursor_bounds.size.width, px(1.)) }, cursor_colour)),
                (true, _) => {
                    window.paint_quad(fill(cursor_bounds, cursor_colour));
                    // The glyph under a block cursor draws in the page's colour.
                    if let Some(c) = cells.filter(|c| !c.text.is_empty() && !c.invisible) {
                        let s = vt::Segment { col, cells: if wide { 2 } else { 1 }, text: c.text.clone(), fg: frame.background, bg: None, bold: c.bold, italic: c.italic, faint: false, underline: false, strikethrough: false, wide };
                        let line = shape(window, &s.text, rgb_hsla(frame.background), &s);
                        let _ = line.paint(cursor_bounds.origin, ch, TextAlign::Left, None, window, cx);
                    }
                }
            }
        }
    }
    // Text an input method is composing sits at the cursor, underlined, over the page.
    if let Some(text) = p.marked.as_deref().filter(|t| !t.is_empty()) {
        let s = vt::Segment { col: 0, cells: 0, text: text.to_owned(), fg: frame.foreground, bg: None, bold: false, italic: false, faint: false, underline: true, strikethrough: false, wide: true };
        let line = shape(window, text, rgb_hsla(frame.foreground), &s);
        window.paint_quad(fill(Bounds { origin: cursor_bounds.origin, size: size(line.width().max(cw), ch) }, rgb_hsla(frame.background)));
        let _ = line.paint(cursor_bounds.origin, ch, TextAlign::Left, None, window, cx);
    }
    cursor_bounds
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_draws_at_most_the_budget_of_new_glyphs_after_its_first_segment() {
        let mut b = Budget::default();
        assert!(b.admits(0));
        // The first segment with new characters draws however many it holds.
        assert!(b.admits(NEW_GLYPHS_PER_FRAME + 10));
        assert!(b.admits(0), "a segment of drawn characters costs nothing");
        assert!(!b.admits(1), "past the budget, new characters wait for the next frame");
        let mut b = Budget::default();
        assert!(b.admits(20));
        assert!(b.admits(12));
        assert!(!b.admits(1));
    }
}
