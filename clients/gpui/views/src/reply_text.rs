//! One text of a transcript: what is worked out of it once (`Prepared`), and the element that draws
//! it with everything it paints outside its glyphs (`ReplyText`).
use crate::{chat::{Drawn, FILE_CHIP, LINK, MONO, SELECTION}, maths::Formula};
use gpui::{
    App, Bounds, FontStyle, FontWeight, HighlightStyle, InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _, StrikethroughStyle,
    Styled as _, StyledText, TextLayout, UnderlineStyle, Window, div, px, rgb,
};
use std::{ops::Range, rc::Rc};
use wheel_gpui_core::{chat_links::links_of, design, markdown::{self, Block, Mark, Run, Text}, racks, transcript::ChatType};
use wheel_plugin_view::Scoped;

pub type Links = Rc<Vec<(Range<usize>, String)>>;

/// What a transcript row was drawn from, kept until the row changes.
#[derive(Default)]
pub struct KeptRow {
    /// A reply's blocks with their links, and whether it was still streaming when they were made.
    pub blocks: Option<(bool, Rc<Vec<Block>>)>,
    /// Its texts in the order drawn; a copy reads them.
    pub texts: Vec<Rc<Prepared>>,
    /// Its plain texts with their links.
    pub plain: Vec<(String, Rc<Text>)>,
}

impl KeptRow {
    pub(crate) fn keep(&mut self, block: usize, text: Rc<Prepared>) {
        match self.texts.get_mut(block) {
            Some(at) => *at = text,
            None => self.texts.push(text),
        }
    }
    pub(crate) fn linked(&mut self, text: &str, find: impl Fn(&str) -> Text) -> Rc<Text> {
        if let Some(kept) = self.plain.iter().find(|p| p.0 == text) {
            return kept.1.clone();
        }
        let linked = Rc::new(find(text));
        self.plain.push((text.to_owned(), linked.clone()));
        linked
    }
}

/// A text ready to draw: room made for what is painted over it, its styles, and what is painted.
#[derive(Default)]
pub struct Prepared {
    from: Text,
    base: u32,
    look: ChatType,
    pub text: SharedString,
    runs: Vec<Run>,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    pub links: Links,
    /// Where each swatch goes, and its 0xRRGGBBAA.
    swatches: Vec<(usize, u32)>,
    /// Where each web link's arrow goes.
    arrows: Vec<usize>,
    /// The web links, each with dots under it.
    pages: Vec<Range<usize>>,
    /// Each chip's ground.
    chips: Vec<(Range<usize>, u32)>,
    code: Vec<Range<usize>>,
    /// The timestamps written in it and what hovering each says.
    times: Vec<(Range<usize>, String)>,
    /// Each inline formula: where its mark starts, its picture and the scale it draws at.
    formulas: Vec<(usize, Rc<Formula>, f32)>,
}

impl Prepared {
    /// `formula` typesets one and says how many narrow spaces it takes.
    pub(crate) fn new(text: &str, runs: &[Run], base: u32, look: ChatType, mut formula: impl FnMut(&str) -> Option<(Rc<Formula>, f32, usize)>) -> Self {
        let from = Text { text: text.to_owned(), runs: runs.to_vec() };
        let mut fitted = vec![];
        let roomed = markdown::formula_room(text, runs, |tex| {
            let (formula, scale, spaces) = formula(tex)?;
            fitted.push((formula, scale));
            Some(spaces)
        });
        let (text, runs) = roomed.map_or_else(|| (text.to_owned(), runs.to_vec()), |(text, runs, _)| (text, runs));
        let (text, runs, swatches, arrows) = match markdown::with_room(&text, &runs) {
            Some(r) => (r.text, r.runs, r.swatches, r.arrows),
            None => (text, runs, vec![], vec![]),
        };
        // Where each formula's mark starts, in order, after any swatch room moved it along.
        let placed = text.char_indices().filter(|&(at, c)| markdown::is_formula_mark(c) && !text[..at].ends_with(markdown::is_formula_mark)).map(|(at, _)| at);
        let formulas = if fitted.is_empty() { vec![] } else { placed.zip(fitted).map(|(at, (formula, scale))| (at, formula, scale)).collect() };
        Self {
            highlights: highlight_runs(&text, &runs, None, base, look),
            links: Rc::new(links_of(&runs)),
            pages: runs.iter().filter(|r| r.mark.link.as_deref().is_some_and(markdown::is_page)).map(|r| r.range.clone()).collect(),
            chips: runs.iter().filter_map(|r| Some((r.range.clone(), wheel_chat::tags::tag_shades(r.mark.badge?, true).wash))).collect(),
            code: code_ranges(&runs),
            times: hover_times(&text),
            text: text.into(),
            from, base, look, runs, swatches, arrows, formulas,
        }
    }
    /// The source of a block drawn as a picture.
    pub fn source(text: &str) -> Self {
        Self { text: text.to_owned().into(), ..Self::default() }
    }
    /// Whether preparing `text` again would give the same. One with a formula never says so: its
    /// picture may typeset later, and each draw reports what it drew.
    pub(crate) fn made_from(&self, text: &str, runs: &[Run], base: u32, look: ChatType) -> bool {
        self.base == base && self.look == look && self.from.text == text && self.from.runs == runs && !runs.iter().any(|r| r.mark.math.is_some())
    }
}

/// A `Prepared` text as drawn: the selection over it, dots or an underline at its web links, a
/// hover area over each timestamp (one tooltip for the whole text would keep the first time it
/// showed until the pointer left the text), and `over` on its link tags.
pub struct ReplyText {
    id: String,
    text: Rc<Prepared>,
    styled: StyledText,
    hovered: Option<Range<usize>>,
    over: Vec<(Range<usize>, gpui::AnyElement)>,
    record: Option<(Rc<Scoped<Drawn>>, Rc<str>, Drawn)>,
}

impl ReplyText {
    pub(crate) fn new(id: String, text: Rc<Prepared>, selected: Option<Range<usize>>, hovered: Option<Range<usize>>, overlays: Vec<gpui::AnyElement>) -> Self {
        let highlights = match selected {
            Some(selected) => highlight_runs(&text.text, &text.runs, Some(selected), text.base, text.look),
            None => text.highlights.clone(),
        };
        let styled = StyledText::new(text.text.clone()).with_highlights(highlights).with_font_family_overrides(text.code.iter().map(|r| (r.clone(), MONO.into())).collect::<Vec<_>>());
        let over = if overlays.is_empty() { vec![] } else { wheel_gpui_core::link_chips::ranges(&text.text).into_iter().zip(overlays).collect() };
        Self { id, text, styled, hovered, over, record: None }
    }
    pub(crate) fn recorded(mut self, drawn: &Rc<Scoped<Drawn>>, entry: Drawn) -> Self {
        self.record = Some((drawn.clone(), drawn.scope(), entry));
        self
    }
    pub fn layout(&self) -> &TextLayout {
        self.styled.layout()
    }
    fn paint_behind(&self, size: Pixels, window: &mut Window) {
        let (layout, t) = (self.styled.layout(), &*self.text);
        let pages: Vec<_> = t.pages.iter().map(|r| (r.clone(), self.hovered.as_ref().is_some_and(|h| r.start >= h.start && r.end <= h.end))).collect();
        paint_marks(layout, &t.text, &t.chips, &pages, &t.arrows, window);
        let side = size * 0.8;
        for (at, rgba) in &t.swatches {
            let Some(p) = layout.position_for_index(*at) else { continue };
            let origin = gpui::point(p.x + size * 0.4, p.y + (layout.line_height() - side) / 2.);
            window.paint_quad(
                gpui::fill(Bounds::new(origin, gpui::size(side, side)), gpui::rgba(*rgba))
                    .corner_radii(px(2.5))
                    .border_widths(px(0.5))
                    .border_color(gpui::rgba(racks::TEXT_PRIMARY << 8 | 0x40)),
            );
        }
        for bounds in code_boxes(layout, &t.text, &t.code, size) {
            window.paint_quad(gpui::fill(bounds, gpui::rgba(racks::TEXT_PRIMARY << 8 | 0x14)).corner_radii(px(6.)));
        }
    }
    fn paint_formulas(&self, size: Pixels, window: &mut Window) {
        let layout = self.styled.layout();
        for (at, formula, scale) in &self.text.formulas {
            let Some(p) = layout.position_for_index(*at) else { continue };
            // The line's baseline: its middle, down by the x height and a little.
            let baseline = p.y + layout.line_height() / 2. + size * 0.35;
            // One wider than the whole column shrinks to it, and none runs off its right.
            let column = layout.bounds();
            let scale = scale.min(f32::from(column.size.width) / formula.width);
            let left = p.x.min(column.right() - px(formula.width * scale)).max(column.left());
            crate::maths::paint(formula, scale, left, baseline, window);
        }
    }
}

impl gpui::IntoElement for ReplyText {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl gpui::Element for ReplyText {
    type RequestLayoutState = ();
    /// The hover areas and overlays, laid out where this frame put what they lie over.
    type PrepaintState = Vec<gpui::AnyElement>;

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, id: Option<&gpui::GlobalElementId>, inspector: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (gpui::LayoutId, ()) {
        self.styled.request_layout(id, inspector, window, cx)
    }

    fn prepaint(&mut self, id: Option<&gpui::GlobalElementId>, inspector: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, state: &mut (), window: &mut Window, cx: &mut App) -> Vec<gpui::AnyElement> {
        self.styled.prepaint(id, inspector, bounds, state, window, cx);
        if let Some((drawn, scope, entry)) = self.record.take() {
            drawn.push(&scope, entry);
        }
        let layout = self.styled.layout();
        let mut areas = vec![];
        for (n, (range, says)) in self.text.times.iter().enumerate() {
            for (line, area) in line_spans(layout, &self.text.text, range).into_iter().enumerate() {
                let mut el = div()
                    .id(SharedString::from(format!("time-{}-{n}-{line}", self.id)))
                    .w(area.size.width)
                    .h(area.size.height)
                    .tooltip(wheel_plugin_view::tooltip::tip(says))
                    .into_any_element();
                el.prepaint_as_root(area.origin, area.size.map(gpui::AvailableSpace::Definite), window, cx);
                areas.push(el);
            }
        }
        for (range, chip) in self.over.drain(..) {
            let Some(area) = line_spans(layout, &self.text.text, &range).into_iter().next() else { continue };
            let height = px(20.);
            let mut el = div().w(area.size.width).h(height).child(chip).into_any_element();
            let origin = gpui::point(area.origin.x, area.origin.y + (area.size.height - height) / 2.);
            el.prepaint_as_root(origin, gpui::size(area.size.width, height).map(gpui::AvailableSpace::Definite), window, cx);
            areas.push(el);
        }
        areas
    }

    fn paint(&mut self, id: Option<&gpui::GlobalElementId>, inspector: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, state: &mut (), areas: &mut Vec<gpui::AnyElement>, window: &mut Window, cx: &mut App) {
        let size = window.text_style().font_size.to_pixels(window.rem_size());
        self.paint_behind(size, window);
        self.styled.paint(id, inspector, bounds, state, &mut (), window, cx);
        self.paint_formulas(size, window);
        for area in areas {
            area.paint(window, cx);
        }
    }
}

/// The box `range` of `text` covers on each line `layout` draws it on. GPUI gives the character a
/// line wraps at the end of the line above, so a wrapped line's own left edge is worked out here.
fn line_spans(layout: &TextLayout, text: &str, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
    // (top, first x, last char's x) of each line.
    let mut lines: Vec<(Pixels, Pixels, Pixels)> = vec![];
    for (ix, _) in text[range.clone()].char_indices() {
        let Some(p) = layout.position_for_index(range.start + ix) else { continue };
        match lines.last_mut() {
            Some(line) if line.0 == p.y => line.2 = p.x,
            _ => lines.push((p.y, p.x, p.x)),
        }
    }
    let end = layout.position_for_index(range.end);
    let (height, left) = (layout.line_height(), layout.bounds().left());
    let count = lines.len();
    lines.into_iter().enumerate().filter_map(|(n, (y, first, last))| {
        // A centred line starts away from the left edge: its first character is about this wide.
        let x0 = if n == 0 { first } else if first - left < height { left } else { first - height * 0.35 };
        let right = if n + 1 < count { last } else { end.filter(|e| e.y == y).map_or(last + height / 2., |e| e.x) };
        (right > x0).then(|| Bounds::from_corners(gpui::point(x0, y), gpui::point(right, y + height)))
    }).collect()
}

/// The marks a text draws outside its glyphs: a wash behind each chip, dots under each web link,
/// which its own underline replaces while the pointer is on it, and the arrow after it.
fn paint_marks(layout: &TextLayout, text: &str, chips: &[(Range<usize>, u32)], pages: &[(Range<usize>, bool)], arrows: &[usize], window: &mut Window) {
    let size = window.text_style().font_size.to_pixels(window.rem_size());
    for (range, wash) in chips {
        let height = size * 1.43;
        for b in line_spans(layout, text, range) {
            let top = b.top() + (b.size.height - height) / 2.;
            window.paint_quad(gpui::fill(Bounds::new(gpui::point(b.left(), top), gpui::size(b.size.width, height)), rgb(*wash)).corner_radii(height / 2.));
        }
    }
    let quiet = rgb(design::DARK.text_2);
    for (range, _) in pages.iter().filter(|(_, hovered)| !hovered) {
        for b in line_spans(layout, text, range) {
            let y = b.top() + b.size.height / 2. + size * 0.62;
            let mut line = gpui::PathBuilder::stroke(px(1.)).dash_array(&[px(1.), px(1.5)]);
            line.move_to(gpui::point(b.left(), y));
            line.line_to(gpui::point(b.right(), y));
            if let Ok(path) = line.build() {
                window.paint_path(path, quiet);
            }
        }
    }
    for at in arrows {
        let Some(p) = layout.position_for_index(*at) else { continue };
        let side = size * 0.45;
        let (left, top) = (p.x + size * 0.28, p.y + (layout.line_height() - side) / 2.);
        let mut arrow = gpui::PathBuilder::stroke(px(1.2));
        arrow.move_to(gpui::point(left, top + side));
        arrow.line_to(gpui::point(left + side, top));
        arrow.move_to(gpui::point(left + side * 0.15, top));
        arrow.line_to(gpui::point(left + side, top));
        arrow.line_to(gpui::point(left + side, top + side * 0.85));
        if let Ok(path) = arrow.build() {
            window.paint_path(path, quiet);
        }
    }
}

/// The timestamps written in `text` and what hovering each says.
pub fn hover_times(text: &str) -> Vec<(Range<usize>, String)> {
    use wheel_gpui_core::strip::{hover_time, local_time, timestamps};
    timestamps(text).into_iter().map(|(r, unix)| (r.clone(), hover_time(&text[r], &local_time(unix)))).collect()
}

/// The byte ranges of `runs` set as inline code, sorted and merged.
fn code_ranges(runs: &[Run]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = vec![];
    for r in markdown::flatten(runs).into_iter().filter(|r| r.mark.code) {
        match out.last_mut() {
            Some(last) if last.end == r.range.start => last.end = r.range.end,
            _ => out.push(r.range),
        }
    }
    out
}

/// The rounded boxes behind inline code (RowView.swift's `InlineCodeBoxes`): one per line each
/// range of `text` covers in `layout`, 4 points wider on each side and as tall as the type.
fn code_boxes(layout: &TextLayout, text: &str, ranges: &[Range<usize>], size: Pixels) -> Vec<Bounds<Pixels>> {
    let height = size * 1.2;
    ranges.iter().flat_map(|range| line_spans(layout, text, range)).map(|line| {
        let top = line.top() + (line.size.height - height) / 2.;
        Bounds::from_corners(gpui::point(line.left() - px(4.), top), gpui::point(line.right() + px(4.), top + height))
    }).collect()
}

/// GPUI highlight runs for `text`: the marks' styles, with the selection's background laid over
/// `selected`. Ranges come out sorted and disjoint, as `StyledText` needs.
fn highlight_runs(text: &str, runs: &[Run], selected: Option<Range<usize>>, base: u32, look: ChatType) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut all: Vec<Run> = runs.to_vec();
    if let Some(sel) = selected {
        let (mut a, mut b) = (sel.start, sel.end);
        while !text.is_char_boundary(a) {
            a -= 1;
        }
        while !text.is_char_boundary(b) {
            b += 1;
        }
        all.push(Run { range: a..b, mark: Mark { selected: true, ..Mark::default() } });
    }
    markdown::flatten(&all).into_iter().map(|r| (r.range, style_of(&r.mark, base, look))).collect()
}

fn style_of(mark: &Mark, base: u32, look: ChatType) -> HighlightStyle {
    let mut style = HighlightStyle { color: Some(rgb(mark.color.unwrap_or(base)).into()), ..HighlightStyle::default() };
    if mark.bold {
        style.font_weight = Some(FontWeight(look.bold_weight));
        if mark.color.is_none() {
            style.color = Some(rgb(look.bold_colour()).into());
        }
    }
    if mark.italic {
        style.font_style = Some(FontStyle::Italic);
    }
    if let Some(badge) = mark.badge {
        style.color = Some(rgb(wheel_chat::tags::tag_shades(badge, true).text).into());
        style.font_weight = Some(FontWeight(550.));
    }
    if mark.link.as_deref().is_some_and(markdown::is_page) {
        // Its dots and arrow are painted (`paint_marks`).
        style.color = Some(rgb(racks::TEXT_STRONG).into());
    } else if let Some(link) = &mark.link {
        style.color = Some(rgb(LINK).into());
        style.underline = Some(UnderlineStyle { thickness: px(1.), color: None, wavy: false });
        // A file link is a chip, its buttons on its card (`link_card`).
        if link.starts_with("wheel://file/") {
            style.background_color = Some(rgb(FILE_CHIP).into());
        }
    }
    if mark.strike {
        style.strikethrough = Some(StrikethroughStyle { thickness: px(1.), color: None });
    }
    if mark.selected {
        style.background_color = Some(rgb(SELECTION).into());
    }
    style
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bold_is_strong_unless_the_run_has_its_own_colour() {
        let bold = |mark: Mark| style_of(&mark, racks::TEXT_REPLY, ChatType::default());
        let plain = bold(Mark { bold: true, ..Mark::default() });
        assert_eq!((plain.color, plain.font_weight), (Some(rgb(racks::TEXT_STRONG).into()), Some(FontWeight(700.))));
        assert_eq!(bold(Mark { bold: true, color: Some(0xff0000), ..Mark::default() }).color, Some(rgb(0xff0000).into()));
        assert_eq!(bold(Mark { bold: true, link: Some("https://a.b".into()), ..Mark::default() }).color, Some(rgb(racks::TEXT_STRONG).into()));
        assert_eq!(bold(Mark { bold: true, link: Some("wheel://pane/p1".into()), ..Mark::default() }).color, Some(rgb(LINK).into()));
        assert_eq!(bold(Mark::default()).color, Some(rgb(racks::TEXT_REPLY).into()));
    }

    #[test]
    fn code_ranges_merge_touching_runs() {
        let code = |r: Range<usize>, bold: bool| Run { range: r, mark: Mark { code: true, bold, ..Mark::default() } };
        assert_eq!(code_ranges(&[code(2..4, false), code(4..6, true), code(8..9, false)]), vec![2..6, 8..9]);
    }

    #[test]
    fn a_kept_text_is_made_again_only_when_it_changed() {
        let look = ChatType::default();
        let link = Run { range: 0..4, mark: Mark { link: Some("https://example.com".into()), ..Mark::default() } };
        let made = Prepared::new("Page and more", std::slice::from_ref(&link), 1, look, |_| None);
        assert!(made.made_from("Page and more", std::slice::from_ref(&link), 1, look));
        assert!(!made.made_from("Page and less", std::slice::from_ref(&link), 1, look));
        assert!(!made.made_from("Page and more", &[], 1, look));
        assert!(!made.made_from("Page and more", std::slice::from_ref(&link), 2, look));
        assert_eq!((made.links.len(), made.pages.len(), made.arrows.len()), (1, 1, 1));
    }

    #[test]
    fn a_rows_plain_text_is_searched_for_links_once() {
        let (mut row, searched) = (KeptRow::default(), std::cell::Cell::new(0));
        let find = |t: &str| {
            searched.set(searched.get() + 1);
            Text { text: t.to_owned(), runs: vec![] }
        };
        for text in ["a", "b", "a", "b"] {
            assert_eq!(row.linked(text, find).text, text);
        }
        assert_eq!(searched.get(), 2);
    }
}
