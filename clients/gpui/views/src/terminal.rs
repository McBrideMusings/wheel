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

/// The most characters a frame draws for the first time. Only non-ASCII characters count (CJK,
/// emoji, box drawing): the text system rasterizes a glyph on the main thread the first time its
/// window draws it (about 0.4 ms each), so a screen of hundreds of new ones drew in one frame of
/// 100-500 ms. A character over the limit draws as a blank cell until a later frame; the ASCII and
/// the already drawn characters beside it draw at once, so no line goes blank.
pub const NEW_GLYPHS_PER_FRAME: usize = 32;

/// A face as the set below keys it: the size's bits, bold, italic.
type Face = (u32, bool, bool);

/// The non-ASCII characters one window has drawn at one scale factor, by font family and face.
/// GPUI's glyph atlas belongs to a window's renderer, so a second window, or this one on a display
/// with another scale factor, starts with none.
#[derive(Default)]
struct Warm(std::collections::HashMap<String, std::collections::HashSet<(Face, char)>>);

#[derive(Default)]
struct Drawn {
    windows: std::collections::HashMap<(u64, u32), Warm>,
    /// Set while a one-shot render draws its single frame: nothing waits for a next one.
    everything: bool,
    /// The sweep of closed windows is registered.
    watching: bool,
    /// Each window's new characters drawn so far this frame, across its terminals, and whether the
    /// window's next frame is set to start it again.
    frame_new: std::collections::HashMap<u64, (usize, bool)>,
}

impl Global for Drawn {}

impl Drawn {
    /// `window`'s set at `scale`, taken for a paint; the window's sets at other scales are gone.
    fn take(&mut self, window: u64, scale: u32) -> Warm {
        self.windows.retain(|(w, s), _| *w != window || *s == scale);
        self.windows.remove(&(window, scale)).unwrap_or_default()
    }

    fn put(&mut self, window: u64, scale: u32, warm: Warm) {
        self.windows.insert((window, scale), warm);
    }

    fn forget(&mut self, window: u64) {
        self.windows.retain(|(w, _), _| *w != window);
        self.frame_new.remove(&window);
    }

    /// The say over `window`'s characters for one terminal's paint: the frame's count so far
    /// carries over from the window's other terminals.
    fn glyphs(&mut self, window: u64, scale: u32) -> Glyphs {
        let new = self.frame_new.get(&window).map_or(0, |(n, _)| *n);
        Glyphs { everything: self.everything, warm: self.take(window, scale), new, held: false }
    }

    /// Takes back what a paint used. True when the window's next frame must start its count again
    /// and nothing has said so yet.
    fn finish(&mut self, window: u64, scale: u32, glyphs: Glyphs) -> bool {
        self.put(window, scale, glyphs.warm);
        let entry = self.frame_new.entry(window).or_default();
        entry.0 = glyphs.new;
        let schedule = glyphs.new > 0 && !entry.1;
        entry.1 |= schedule;
        schedule
    }

    /// The window's next frame starts: its terminals may draw new characters again.
    fn end_frame(&mut self, window: u64) {
        self.frame_new.remove(&window);
    }
}

/// Draws the window's frame now with every terminal's text whole, for a render to an image: that
/// draws one frame and no follow-up comes for the characters a terminal would hold back.
pub fn draw_whole(window: &mut Window, cx: &mut App) {
    whole(cx, |cx| window.draw(cx).clear());
}

/// Runs `draw` with the whole-text drawing on, and puts the flag back as it was, panic included.
fn whole(cx: &mut App, draw: impl FnOnce(&mut App)) {
    let before = std::mem::replace(&mut cx.default_global::<Drawn>().everything, true);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw(cx)));
    cx.default_global::<Drawn>().everything = before;
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

/// Turns the whole-text drawing on for every frame: the check binary, whose images are each one frame.
pub fn draw_everything(cx: &mut App) {
    cx.default_global::<Drawn>().everything = true;
}

/// One frame's say over the characters it has not drawn before, against `NEW_GLYPHS_PER_FRAME`.
struct Glyphs {
    warm: Warm,
    new: usize,
    everything: bool,
    /// Some character waited: the window draws another frame.
    held: bool,
}

impl Glyphs {
    /// Whether `c` may draw in this frame: ASCII, space and a character drawn before always; a new
    /// one while the frame's limit holds, and then it counts as drawn.
    fn admit(&mut self, family: &str, face: Face, c: char) -> bool {
        if c.is_ascii() || c.is_whitespace() {
            return true;
        }
        if !self.warm.0.contains_key(family) {
            self.warm.0.insert(family.to_owned(), Default::default());
        }
        let set = self.warm.0.get_mut(family).expect("inserted above");
        if set.contains(&(face, c)) {
            return true;
        }
        if !self.everything && self.new >= NEW_GLYPHS_PER_FRAME {
            self.held = true;
            return false;
        }
        set.insert((face, c));
        if !self.everything {
            self.new += 1;
        }
        true
    }

    /// Text that draws whatever the limit (composing text): its characters count as drawn.
    fn force(&mut self, family: &str, face: Face, text: &str) {
        for c in text.chars().filter(|c| !c.is_ascii() && !c.is_whitespace()) {
            if self.warm.0.entry(family.to_owned()).or_default().insert((face, c)) && !self.everything {
                self.new += 1;
            }
        }
    }

    /// `text` with each character that must wait made blank: a space where it took a cell, nothing
    /// where it took none. None when every character may draw, which allocates nothing.
    fn drawable(&mut self, family: &str, face: Face, text: &str) -> Option<String> {
        if text.is_ascii() {
            return None;
        }
        let mut out: Option<String> = None;
        for (i, c) in text.char_indices() {
            if !self.admit(family, face, c) {
                let out = out.get_or_insert_with(|| text[..i].to_owned());
                if unicode_width::UnicodeWidthChar::width(c) != Some(0) {
                    out.push(' ');
                }
            } else if let Some(out) = out.as_mut() {
                out.push(c);
            }
        }
        out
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
    let id = window.window_handle().window_id().as_u64();
    let scale = window.scale_factor().to_bits();
    let watch = {
        let d = cx.default_global::<Drawn>();
        !std::mem::replace(&mut d.watching, true)
    };
    if watch {
        cx.on_window_closed(|cx, closed| cx.default_global::<Drawn>().forget(closed.as_u64())).detach();
    }
    let mut glyphs = cx.default_global::<Drawn>().glyphs(id, scale);
    let family = p.family.as_str();
    let size_bits = p.points.to_bits();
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
            let face = (size_bits, s.bold, s.italic);
            let text = if s.wide {
                // A wide cell is a segment of its own: it draws whole or waits whole.
                if !s.text.chars().all(|c| glyphs.admit(family, face, c)) {
                    continue;
                }
                None
            } else {
                glyphs.drawable(family, face, &s.text)
            };
            let shown = text.as_deref().unwrap_or(&s.text);
            if shown.trim().is_empty() && !s.underline && !s.strikethrough {
                continue;
            }
            let line = shape(window, shown, colour(s), s);
            let _ = line.paint(point(x0 + cw * f32::from(s.col), y), ch, TextAlign::Left, None, window, cx);
        }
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
                    if let Some(c) = cells.filter(|c| !c.text.is_empty() && !c.invisible && c.text.chars().all(|ch| glyphs.admit(family, (size_bits, c.bold, c.italic), ch))) {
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
        glyphs.force(family, (size_bits, false, false), text);
        let s = vt::Segment { col: 0, cells: 0, text: text.to_owned(), fg: frame.foreground, bg: None, bold: false, italic: false, faint: false, underline: true, strikethrough: false, wide: true };
        let line = shape(window, text, rgb_hsla(frame.foreground), &s);
        window.paint_quad(fill(Bounds { origin: cursor_bounds.origin, size: size(line.width().max(cw), ch) }, rgb_hsla(frame.background)));
        let _ = line.paint(cursor_bounds.origin, ch, TextAlign::Left, None, window, cx);
    }
    let held = glyphs.held;
    if cx.default_global::<Drawn>().finish(id, scale, glyphs) {
        window.on_next_frame(move |_, cx| cx.default_global::<Drawn>().end_frame(id));
    }
    if held {
        window.request_animation_frame();
    }
    cursor_bounds
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glyphs(everything: bool) -> Glyphs {
        Glyphs { warm: Warm::default(), new: 0, everything, held: false }
    }
    const FACE: Face = (13, false, false);

    #[test]
    fn ascii_and_drawn_characters_never_wait_and_new_ones_stop_at_the_limit() {
        let mut g = glyphs(false);
        assert_eq!(g.drawable("F", FACE, "plain ascii 80x24"), None);
        let cjk: String = (0..NEW_GLYPHS_PER_FRAME as u32 + 3).map(|i| char::from_u32(0x4e00 + i).unwrap()).collect();
        let text = format!("ls {cjk} $");
        let shown = g.drawable("F", FACE, &text).expect("three characters wait");
        assert!(g.held);
        assert_eq!(g.new, NEW_GLYPHS_PER_FRAME);
        assert!(shown.starts_with("ls ") && shown.ends_with("   $"), "the neighbours draw and the held three are blank cells: {shown:?}");
        assert_eq!(shown.chars().count(), text.chars().count(), "no cell moves");
        // The next frame draws the rest; what drew before needs no room.
        g.new = 0;
        g.held = false;
        assert_eq!(g.drawable("F", FACE, &text), None);
        assert!(!g.held);
    }

    #[test]
    fn a_held_combining_mark_takes_no_cell_and_bold_is_another_face() {
        let mut g = glyphs(false);
        g.new = NEW_GLYPHS_PER_FRAME;
        assert_eq!(g.drawable("F", FACE, "e\u{301}x").as_deref(), Some("ex"));
        g.new = 0;
        assert_eq!(g.drawable("F", FACE, "你").as_deref(), None);
        g.new = NEW_GLYPHS_PER_FRAME;
        assert_eq!(g.drawable("F", FACE, "你"), None);
        assert_eq!(g.drawable("F", (13, true, false), "你").as_deref(), Some(" "), "bold rasterizes it again");
        assert_eq!(g.drawable("G", FACE, "你").as_deref(), Some(" "), "another family too");
    }

    #[test]
    fn a_one_shot_render_holds_nothing_back() {
        let mut g = glyphs(true);
        let cjk: String = (0..200u32).map(|i| char::from_u32(0x4e00 + i).unwrap()).collect();
        assert_eq!(g.drawable("F", FACE, &cjk), None);
        assert!(!g.held);
    }

    #[test]
    fn two_terminals_in_one_frame_share_the_windows_limit_and_the_next_frame_starts_over() {
        let word = |from: u32| -> String { (from..from + 30).map(|i| char::from_u32(0x4e00 + i).unwrap()).collect() };
        let mut d = Drawn::default();
        let mut first = d.glyphs(1, 2);
        assert_eq!(first.drawable("F", FACE, &word(0)), None, "30 of the 32 fit");
        assert!(d.finish(1, 2, first), "the first paint asks for the frame's reset");
        let mut second = d.glyphs(1, 2);
        let shown = second.drawable("F", FACE, &word(100)).expect("the second terminal has only 2 left");
        assert_eq!(shown.chars().filter(|c| !c.is_whitespace()).count(), 2);
        assert!(second.held);
        assert!(!d.finish(1, 2, second), "the reset is already asked for");
        assert_eq!(d.frame_new[&1].0, NEW_GLYPHS_PER_FRAME);
        d.end_frame(1);
        let mut third = d.glyphs(1, 2);
        assert!(third.drawable("F", FACE, &word(100)).is_none(), "next frame: the held rest draws, 28 of 32");
        assert_eq!(d.glyphs(2, 2).new, 0, "another window has its own count");
    }

    #[gpui::test]
    fn a_whole_draw_puts_the_flag_back_as_it_found_it(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let on = |cx: &mut App| cx.default_global::<Drawn>().everything;
            assert!(!on(cx));
            whole(cx, |cx| {
                assert!(on(cx));
                whole(cx, |cx| assert!(on(cx)));
                assert!(on(cx), "a nested draw leaves it on");
            });
            assert!(!on(cx));
            draw_everything(cx);
            whole(cx, |_| {});
            assert!(on(cx), "a check run's whole-text setting outlives a snapshot");
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| whole(cx, |_| panic!("draw failed"))));
            assert!(panicked.is_err() && on(cx), "a panicking draw restores it too");
        });
    }

    #[test]
    fn a_windows_set_is_its_own_per_scale_and_goes_with_the_window() {
        let (a, b) = (1, 2);
        let mut d = Drawn::default();
        let mut w = d.take(a, 2);
        w.0.entry("F".to_owned()).or_default().insert((FACE, '你'));
        d.put(a, 2, w);
        assert!(d.take(b, 2).0.is_empty(), "a second window starts with nothing drawn");
        assert!(d.take(a, 1).0.is_empty(), "so does the same window at another scale");
        assert!(d.windows.keys().all(|(_, s)| *s == 1), "the scale it left is dropped: {:?}", d.windows.keys().collect::<Vec<_>>());
        let mut d = Drawn::default();
        d.put(a, 2, Warm::default());
        d.put(b, 2, Warm::default());
        d.forget(a);
        assert_eq!(d.windows.keys().map(|(w, _)| *w).collect::<Vec<_>>(), vec![b]);
    }
}
