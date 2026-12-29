//! An agent transcript's texts and reply blocks as WheelUI's `ChatRich` draws them: paragraphs,
//! headings, lists, code with its language and Copy, quotes, tables, rules, pictures, Mermaid
//! diagrams and charts, and the person's message bubble. Each text is recorded in `drawn` when it
//! paints, so a client can map a point to a byte (selection, links). A press on a picture goes to
//! the client through `Texts::open_link`.
use crate::{charts, diagrams};
use gpui::{
    rems,
    App, ClipboardItem, FontStyle, FontWeight, HighlightStyle, InteractiveElement as _, MouseButton, ParentElement as _, StatefulInteractiveElement as _, StrikethroughStyle,
    Styled as _, StyledImage as _, StyledText, TextLayout, UnderlineStyle, Window, canvas, div, prelude::FluentBuilder as _, px, relative, rgb, IntoElement as _,
};
use std::{cell::RefCell, collections::{HashMap, HashSet}, ops::Range, rc::Rc};
use wheel_chat::{
    fences::{DiffFenceKind, DiffFenceLine, diff_fence},
    metrics::ChatMetrics,
};
use wheel_gpui_core::{
    transcript::ChatType,
    chat_links::{Held, Target, in_dir},
    markdown::{self, Block, Mark, Run, Text},
    design, racks,
};
pub use wheel_chat::METRICS;
use wheel_chat::metrics::{HEADING_LINE_HEIGHT, block_gap, heading_metrics, line_spacing};
use wheel_plugin_view::{
    Scoped,
    symbols::{Raster, Symbols, symbol},
    images::{ImageState, Load, file_of, fitted, is_video, is_web, source},
};

/// Code blocks' highlight runs, by (language, code).
pub type Highlights = RefCell<HashMap<(String, String), Option<Rc<Vec<Run>>>>>;

/// The background of selected text.
pub const SELECTION: u32 = racks::SELECT_NAVY;
/// A transcript link, the one under the pointer, and a file link's chip ground.
pub const LINK: u32 = racks::ACCENT;
pub const LINK_HOVER: u32 = racks::CODE_CHIP_TEXT;
pub const FILE_CHIP: u32 = racks::CODE_CHIP_BG;
/// A code block's ground, its language and Copy, and its code: WheelUI's `CodeTheme.wheelMuted`
/// in the dark.
pub const CODE_BG: u32 = design::DARK.surface;
pub const CODE_DIM: u32 = 0x7a7a7e;
pub const CODE_PLAIN: u32 = 0xd6d6d6;
/// The tints of a diff fence's added and removed rows: WheelUI's `DiffFenceView`.
const ADDED_ROW: u32 = 0x30d15824;
const REMOVED_ROW: u32 = 0xff453a24;
/// The rule under each row of a table.
pub const TABLE_RULE: u32 = design::DARK.line_subtle;
/// The family inline code and code blocks are set in.
pub const MONO: &str = "Menlo";

/// A place in an agent's transcript: a row (by position), a text within it (by order drawn), and a
/// byte offset into that text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub row: usize,
    pub block: usize,
    pub offset: usize,
}

/// A pointer selection over one agent's transcript; empty while `anchor == head`.
#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    pub agent: String,
    pub anchor: Pos,
    pub head: Pos,
    pub dragging: bool,
}
impl Selection {
    pub fn range(&self) -> (Pos, Pos) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
    /// The byte range of the text at (`row`, `block`) with `len` bytes that lies inside the selection.
    pub fn slice(&self, row: usize, block: usize, len: usize) -> Option<Range<usize>> {
        let (a, b) = self.range();
        let key = (row, block);
        if self.is_empty() || key < (a.row, a.block) || key > (b.row, b.block) {
            return None;
        }
        let start = if key == (a.row, a.block) { a.offset.min(len) } else { 0 };
        let end = if key == (b.row, b.block) { b.offset.min(len) } else { len };
        (start < end).then_some(start..end)
    }
}

/// One transcript text as drawn: what it is, and the layout that maps pixels to bytes.
#[derive(Clone)]
pub struct Drawn {
    pub agent: String,
    pub row: usize,
    pub block: usize,
    /// `reply`, `heading`, `list`, `code`, `quote`, `table`, `user`, `thought`, `notice` or `error`.
    pub kind: &'static str,
    pub language: Option<String>,
    pub highlighted: bool,
    pub text: String,
    /// The links in `text`: (byte range, address).
    pub links: Vec<(Range<usize>, String)>,
    pub layout: TextLayout,
}

/// A drawn block with no text of its own, as painted: where a pointer can select it.
#[derive(Clone)]
pub struct Picture {
    pub agent: String,
    pub row: usize,
    pub block: usize,
    /// Its source's length: a selection takes all of it or none.
    pub len: usize,
    pub bounds: gpui::Bounds<gpui::Pixels>,
}

/// A code block's place: its agent, row and text in the row.
type Place = (String, usize, usize);

/// The code blocks whose wrap button was pressed, which draw the other way from `code.wrap`, and
/// where each button on screen is, in drawing order.
#[derive(Clone, Default)]
pub struct Wraps {
    pressed: Rc<RefCell<HashSet<Place>>>,
    pub buttons: Rc<Scoped<(Place, (f32, f32))>>,
}

impl Wraps {
    /// Each drawn block's button as `/state` lists it: its place, where to press it and whether it is on.
    pub fn json(&self) -> serde_json::Value {
        let pressed = self.pressed.borrow();
        self.buttons.borrow().iter().map(|(p, at)| serde_json::json!({"agent": p.0, "row": p.1, "block": p.2, "at": [at.0, at.1], "pressed": pressed.contains(p)})).collect()
    }
}

/// What a press on a picture asks the client: open `address` for `agent`, with the keys held.
pub type OpenLink = Rc<dyn Fn(&str, &str, Held, &mut Window, &mut App)>;

/// Hands out the texts of one row in drawing order, recording each in `drawn` and painting the
/// selection's part of it.
pub struct Texts<'a> {
    pub agent: String,
    pub row: usize,
    pub next: usize,
    pub selection: Option<&'a Selection>,
    /// The hovered link in this row: (block, byte range).
    pub hover: Option<(usize, Range<usize>)>,
    pub drawn: &'a Rc<Scoped<Drawn>>,
    pub pictures: &'a Rc<Scoped<Picture>>,
    /// The row's texts in block order, when the row's are not kept yet.
    pub kept: Option<Vec<String>>,
    /// The replies' images, and the directory this agent's relative paths start from.
    pub images: &'a ImageState,
    pub dir: String,
    pub diagrams: &'a diagrams::Diagrams,
    /// How many Mermaid blocks this row has drawn so far.
    pub diagram: usize,
    pub charts: &'a charts::Charts,
    /// How many chart blocks this row has drawn so far.
    pub chart: usize,
    pub open_link: OpenLink,
    /// The colour of body text: a reply is muted against its bold, a file preview is not.
    pub body: u32,
    /// The `chat.*` text settings the row draws with.
    pub look: ChatType,
    /// The column is too thin for the parts of a card side by side (`metrics::narrow`).
    pub narrow: bool,
    pub wraps: &'a Wraps,
    /// What to draw over each link tag of the text `styled` makes next, in order.
    pub overlays: Vec<gpui::AnyElement>,
    /// The layout of the text `styled` made last.
    pub last_layout: Option<TextLayout>,
    /// SF Symbols drawn so far, and the platform's raster for them.
    pub symbols: &'a Symbols,
    pub raster: Raster,
}
impl Texts<'_> {
    /// A text with `runs` already flat; `base` is its colour where no run says otherwise. It is
    /// recorded in `drawn` when it is painted: a list builds some rows only to measure them,
    /// and those are never painted.
    pub fn styled(&mut self, kind: &'static str, text: &str, runs: &[Run], base: u32, language: Option<&str>, highlighted: bool) -> gpui::Div {
        let block = self.next;
        self.next += 1;
        // Room for each inline formula that typesets; its picture is painted over it.
        let (size, line, family) = (self.look.size, self.look.size * self.look.line_height as f32, self.look.family);
        let (formulas, agent) = (&self.diagrams.formulas, &self.agent);
        let mut fitted = vec![];
        let formula_roomed = markdown::formula_room(text, runs, |tex| {
            let drawn = formulas.draw(tex, false, base, size);
            formulas.show(agent, tex, false, drawn.as_ref().map(|f| (f.width, f.height)).map_err(String::as_str));
            let formula = drawn.ok()?;
            // A tall one shrinks to the line.
            let scale = (line / formula.height).min(1.);
            let spaces = (formula.width * scale / formulas.space(family, size)).ceil() as usize;
            fitted.push((formula, scale));
            Some(spaces.max(1))
        });
        let (text, runs) = match &formula_roomed {
            Some((text, runs, _)) => (text.as_str(), runs.as_slice()),
            None => (text, runs),
        };
        let roomed = markdown::with_room(text, runs);
        let (text, runs, swatches, arrows) = match &roomed {
            Some(r) => (r.text.as_str(), r.runs.as_slice(), r.swatches.clone(), r.arrows.clone()),
            None => (text, runs, vec![], vec![]),
        };
        let selected = self.selection.and_then(|s| s.slice(self.row, block, text.len()));
        let mut highlights = highlight_runs(text, runs, selected, base, self.look);
        // Where each formula's mark starts, in order, after any swatch room moved it along.
        let placed: Vec<usize> = if fitted.is_empty() {
            vec![]
        } else {
            text.char_indices().filter(|&(at, c)| markdown::is_formula_mark(c) && !text[..at].ends_with(markdown::is_formula_mark)).map(|(at, _)| at).collect()
        };
        let code = code_ranges(runs);
        let styled = StyledText::new(text.to_owned()).with_highlights(highlights).with_font_family_overrides(code.iter().map(|r| (r.clone(), MONO.into())).collect::<Vec<_>>());
        self.last_layout = Some(styled.layout().clone());
        if let Some(kept) = &mut self.kept {
            kept.push(text.to_owned());
        }
        let entry = Drawn { agent: self.agent.clone(), row: self.row, block, kind, language: language.map(str::to_owned), highlighted, text: text.to_owned(), links: wheel_gpui_core::chat_links::links_of(runs), layout: styled.layout().clone() };
        let (drawn, scope) = (self.drawn.clone(), self.drawn.scope());
        let (layout, words) = (styled.layout().clone(), text.to_owned());
        let swatch_at = styled.layout().clone();
        let hovered = self.hover.as_ref().filter(|(b, _)| *b == block).map(|(_, r)| r.clone());
        let pages: Vec<(Range<usize>, bool)> = runs.iter().filter(|r| r.mark.link.as_deref().is_some_and(markdown::is_page)).map(|r| (r.range.clone(), hovered.as_ref().is_some_and(|h| r.range.start >= h.start && r.range.end <= h.end))).collect();
        let chips: Vec<(Range<usize>, u32)> = runs.iter().filter_map(|r| Some((r.range.clone(), wheel_chat::tags::tag_shades(r.mark.badge?, true).wash))).collect();
        let (link_layout, link_words) = (styled.layout().clone(), text.to_owned());
        let formula_at = styled.layout().clone();
        div()
            .relative()
            .when(!pages.is_empty() || !chips.is_empty(), |d| {
                d.child(canvas(|_, _, _| (), move |_, _, window, _| paint_marks(&link_layout, &link_words, &chips, &pages, &arrows, window)).absolute().size_0())
            })
            .when_some((!swatches.is_empty()).then_some(swatches), |d, swatches| {
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            let size = window.text_style().font_size.to_pixels(window.rem_size());
                            let side = size * 0.8;
                            for (at, rgba) in &swatches {
                                let Some(p) = swatch_at.position_for_index(*at) else { continue };
                                let origin = gpui::point(p.x + size * 0.4, p.y + (swatch_at.line_height() - side) / 2.);
                                window.paint_quad(
                                    gpui::fill(gpui::Bounds::new(origin, gpui::size(side, side)), gpui::rgba(*rgba))
                                        .corner_radii(px(2.5))
                                        .border_widths(px(0.5))
                                        .border_color(gpui::rgba(racks::TEXT_PRIMARY << 8 | 0x40)),
                                );
                            }
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            })
            .when(!code.is_empty(), |d| {
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            let size = window.text_style().font_size.to_pixels(window.rem_size());
                            for bounds in code_boxes(&layout, &words, &code, size) {
                                window.paint_quad(gpui::fill(bounds, gpui::rgba(racks::TEXT_PRIMARY << 8 | 0x14)).corner_radii(px(6.)));
                            }
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            })
            .child(timed(format!("{}-{}-{block}", self.agent, self.row), text, styled, std::mem::take(&mut self.overlays)))
            .when(!placed.is_empty(), |d| {
                let formulas: Vec<_> = placed.into_iter().zip(fitted).collect();
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            let size = window.text_style().font_size.to_pixels(window.rem_size());
                            for (at, (formula, scale)) in &formulas {
                                let Some(p) = formula_at.position_for_index(*at) else { continue };
                                // The line's baseline: its middle, down by the x height and a little.
                                let baseline = p.y + formula_at.line_height() / 2. + size * 0.35;
                                                // One wider than the whole column shrinks to it, and none runs off its right.
                                let column = formula_at.bounds();
                                let scale = scale.min(f32::from(column.size.width) / formula.width);
                                let left = p.x.min(column.right() - px(formula.width * scale)).max(column.left());
                                crate::maths::paint(formula, scale, left, baseline, window);
                            }
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            })
            .child(canvas(move |_, _, _| drawn.push(&scope, entry), |_, _, _, _| ()).absolute().size_0())
    }
    /// The source of a block drawn as a picture: it takes a block's place in the row, so a
    /// selection across it copies it. Returns `picture`, tinted while it is selected.
    pub fn hidden(&mut self, source: &str, picture: gpui::Div) -> gpui::Div {
        let selected = self.selection.and_then(|s| s.slice(self.row, self.next, source.len())).is_some();
        let (agent, row, block, len) = (self.agent.clone(), self.row, self.next, source.len());
        self.next += 1;
        if let Some(kept) = &mut self.kept {
            kept.push(source.to_owned());
        }
        let (pictures, scope) = (self.pictures.clone(), self.pictures.scope());
        div()
            .relative()
            .child(picture)
            .when(selected, |d| d.child(div().absolute().inset_0().bg(gpui::rgba(SELECTION << 8 | 0x80))))
            .child(canvas(move |bounds, _, _| pictures.push(&scope, Picture { agent, row, block, len, bounds }), |_, _, _, _| ()).absolute().top_0().left_0().size_full())
    }
    pub fn inline(&mut self, kind: &'static str, text: &Text, base: u32) -> gpui::Div {
        self.styled(kind, &text.text, &text.runs, base, None, false)
    }
}

/// `styled`, saying this Mac's time under the pointer on each timestamp written in `text`, and
/// drawing `overlays` over its link tags.
fn timed(id: String, text: &str, styled: StyledText, overlays: Vec<gpui::AnyElement>) -> gpui::AnyElement {
    let times = hover_times(text);
    if times.is_empty() && overlays.is_empty() {
        return styled.into_any_element();
    }
    let over = wheel_gpui_core::link_chips::ranges(text).into_iter().zip(overlays).collect();
    Timed { id, text: text.to_owned(), styled, times, over }.into_any_element()
}

/// A text with a hover area of its own over each timestamp: one tooltip for the whole text would
/// keep the first time it showed until the pointer left the text.
struct Timed {
    id: String,
    text: String,
    styled: StyledText,
    times: Vec<(Range<usize>, String)>,
    over: Vec<(Range<usize>, gpui::AnyElement)>,
}

impl gpui::IntoElement for Timed {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl gpui::Element for Timed {
    type RequestLayoutState = ();
    /// The hover areas, laid out where this frame put their times.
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

    fn prepaint(&mut self, id: Option<&gpui::GlobalElementId>, inspector: Option<&gpui::InspectorElementId>, bounds: gpui::Bounds<gpui::Pixels>, state: &mut (), window: &mut Window, cx: &mut App) -> Vec<gpui::AnyElement> {
        self.styled.prepaint(id, inspector, bounds, state, window, cx);
        let layout = self.styled.layout().clone();
        let mut areas = vec![];
        for (n, (range, says)) in self.times.iter().enumerate() {
            for (line, area) in line_spans(&layout, &self.text, range).into_iter().enumerate() {
                let mut el = div()
                    .id(gpui::SharedString::from(format!("time-{}-{n}-{line}", self.id)))
                    .w(area.size.width)
                    .h(area.size.height)
                    .tooltip(wheel_plugin_view::tooltip::tip(says))
                    .into_any_element();
                el.prepaint_as_root(area.origin, area.size.map(gpui::AvailableSpace::Definite), window, cx);
                areas.push(el);
            }
        }
        for (range, chip) in self.over.drain(..) {
            let Some(area) = line_spans(&layout, &self.text, &range).into_iter().next() else { continue };
            let height = px(20.);
            let mut el = div().w(area.size.width).h(height).child(chip).into_any_element();
            let origin = gpui::point(area.origin.x, area.origin.y + (area.size.height - height) / 2.);
            el.prepaint_as_root(origin, gpui::size(area.size.width, height).map(gpui::AvailableSpace::Definite), window, cx);
            areas.push(el);
        }
        areas
    }

    fn paint(&mut self, id: Option<&gpui::GlobalElementId>, inspector: Option<&gpui::InspectorElementId>, bounds: gpui::Bounds<gpui::Pixels>, state: &mut (), areas: &mut Vec<gpui::AnyElement>, window: &mut Window, cx: &mut App) {
        self.styled.paint(id, inspector, bounds, state, &mut (), window, cx);
        for area in areas {
            area.paint(window, cx);
        }
    }
}

/// The box `range` of `text` covers on each line `layout` draws it on. GPUI gives the character a
/// line wraps at the end of the line above, so a wrapped line's own left edge is worked out here.
fn line_spans(layout: &TextLayout, text: &str, range: &Range<usize>) -> Vec<gpui::Bounds<gpui::Pixels>> {
    // (top, first x, last char's x) of each line.
    let mut lines: Vec<(gpui::Pixels, gpui::Pixels, gpui::Pixels)> = vec![];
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
        (right > x0).then(|| gpui::Bounds::from_corners(gpui::point(x0, y), gpui::point(right, y + height)))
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
            window.paint_quad(gpui::fill(gpui::Bounds::new(gpui::point(b.left(), top), gpui::size(b.size.width, height)), rgb(*wash)).corner_radii(height / 2.));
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
fn code_boxes(layout: &TextLayout, text: &str, ranges: &[Range<usize>], size: gpui::Pixels) -> Vec<gpui::Bounds<gpui::Pixels>> {
    let height = size * 1.2;
    ranges.iter().flat_map(|range| line_spans(layout, text, range)).map(|line| {
        let top = line.top() + (line.size.height - height) / 2.;
        gpui::Bounds::from_corners(gpui::point(line.left() - px(4.), top), gpui::point(line.right() + px(4.), top + height))
    }).collect()
}

/// GPUI highlight runs for `text`: the marks' styles, with the selection's background laid over
/// `selected`. Ranges come out sorted and disjoint, as `StyledText` needs.
pub fn highlight_runs(text: &str, runs: &[Run], selected: Option<Range<usize>>, base: u32, look: ChatType) -> Vec<(Range<usize>, HighlightStyle)> {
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

/// What a press on a reply's icon does.
pub type Press = Rc<dyn Fn(&mut Window, &mut App)>;

/// An icon under a reply (RowView.swift's `actions`): SF Symbol `name` in the secondary colour,
/// with tooltip `tip`, doing `press`; a 26 pt square that fills on hover.
pub fn reply_action(id: String, name: &str, tip: &'static str, symbols: &Symbols, raster: Raster, press: Press) -> gpui::Stateful<gpui::Div> {
    let glyph = symbol(symbols, raster, name, 15., racks::TEXT_SECONDARY).unwrap_or_else(|| div().child(name.to_owned()).into_any_element());
    div()
        .id(gpui::ElementId::Name(id.into()))
        .relative()
        .cursor_pointer()
        .size(px(26.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .text_xs()
        .text_color(rgb(racks::TEXT_SECONDARY))
        .hover(|s| s.bg(gpui::rgba(racks::HOVER_RGBA)).text_color(rgb(racks::TEXT_PRIMARY)))
        .tooltip(wheel_plugin_view::tooltip::tip(tip))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            press(window, cx);
            cx.stop_propagation();
        })
        .child(glyph)
}

/// A message the person sent: a card at the transcript's right, at most 78% of its width (D-Main).
pub fn user_bubble(text: gpui::Div) -> gpui::Div {
    div().max_w(gpui::relative(0.78)).px(px(12.)).py(px(7.)).rounded(px(14.)).bg(rgb(racks::SURFACE_CARD)).text_color(rgb(racks::TEXT_PRIMARY)).child(text)
}

/// The space a block wants above and below it as WheelUI's `chatMarkdownStyle` sets it, in
/// points, and whether it is lines of body text, whose line boxes already hold half the line
/// spacing above and below. Two blocks sit the larger of their two spaces apart, as Textual does.
struct Spacing {
    top: f32,
    bottom: f32,
    text: bool,
}

fn spacing_of(block: &Block, look: ChatType) -> Spacing {
    let m = ChatMetrics { line_height: look.line_height, paragraph_spacing: look.paragraph_spacing, ..METRICS };
    let body = block_gap(m.paragraph_spacing, m.size, m.line_height) as f32;
    match block {
        Block::Alert { .. } => Spacing { top: body, bottom: 0., text: false },
        Block::Paragraph(_) | Block::List(_) | Block::Quote(_) => Spacing { top: body, bottom: 0., text: true },
        Block::Heading { level, .. } => {
            let h = heading_metrics(*level);
            Spacing { top: h.above as f32, bottom: h.below as f32, text: false }
        }
        Block::Code { .. } => Spacing { top: m.code_block_spacing as f32, bottom: 0., text: false },
        Block::Table { .. } => Spacing { top: m.paragraph_spacing as f32 * 0.5, bottom: m.paragraph_spacing as f32, text: false },
        Block::Tags { .. } => Spacing { top: m.paragraph_spacing as f32, bottom: m.paragraph_spacing as f32 * 1.4, text: false },
        Block::Rule | Block::Image { .. } | Block::Math { .. } => Spacing { top: body, bottom: 0., text: false },
    }
}

/// Points between two blocks: the larger space less the half line spacing a text's line box holds.
fn gap_between(above: &Spacing, below: &Spacing, half: f32) -> f32 {
    (above.bottom.max(below.top) - if above.text { half } else { 0. } - if below.text { half } else { 0. }).max(0.)
}

/// A reply's suggested replies are chips, never part of the reply.
fn is_suggestions(block: &Block) -> bool {
    matches!(block, Block::Code { language: Some(l), .. } if l.trim().eq_ignore_ascii_case("suggestions"))
}

/// A reply's blocks in a column, spaced and set at the line height WheelUI's `ChatRich` gives them.
pub fn blocks_el(blocks: &[Block], texts: &mut Texts, highlights: &Highlights, cx: &mut App) -> gpui::Div {
    let look = texts.look;
    let half = line_spacing(METRICS.size, look.line_height) as f32 / 2.;
    let mut col = div().flex().flex_col().line_height(relative(look.line_height as f32)).text_color(rgb(racks::TEXT_PRIMARY));
    let mut above: Option<Spacing> = None;
    for block in blocks.iter().filter(|b| !is_suggestions(b)) {
        let here = spacing_of(block, look);
        let gap = above.as_ref().map_or(0., |a| gap_between(a, &here, half));
        col = col.child(block_el(block, texts, highlights, cx).mt(px(gap)));
        above = Some(here);
    }
    col
}

/// One block of a reply, drawn as WheelUI's `ChatRich` does.
pub fn block_el(block: &Block, texts: &mut Texts, highlights: &Highlights, cx: &mut App) -> gpui::Div {
    texts.diagrams.formulas.ready(texts.look.family, cx);
    match block {
        Block::Math { tex } => math_el(tex, texts),
        Block::Paragraph(t) => div().text_color(rgb(texts.body)).child(texts.inline("reply", t, texts.body)),
        Block::Heading { level, text: t } => {
            let scale = heading_metrics(*level).scale as f32;
            div().line_height(relative(HEADING_LINE_HEIGHT as f32)).font_weight(FontWeight(texts.look.bold_weight)).text_color(rgb(texts.look.bold_colour())).text_size(rems(METRICS.size as f32 / 16. * scale)).child(texts.inline("heading", t, texts.look.bold_colour()))
        }
        Block::List(items) => {
            let size = texts.look.size;
            let mut list = div().flex().flex_col();
            for item in items {
                // The item's text two ems in, a bullet just inside its edge (`ChatListMarker.inset`).
                // The marker sits on the item's first line, a line box tall.
                let marker = if item.marker == "•" {
                    div().h(px(size * texts.look.line_height as f32)).flex().items_center().child(div().size(px(size * 0.4)).rounded_full().bg(rgb(texts.body)))
                } else {
                    div().text_color(rgb(texts.body)).child(item.marker.clone())
                };
                let line = div().flex().pl(px(2. * size * item.depth as f32)).child(div().w(px(2. * size)).flex_none().pl(px(size * 0.55)).child(marker));
                list = list.child(match &item.block {
                    Some(b) => line.child(div().flex_1().min_w_0().child(block_el(b, texts, highlights, cx))),
                    None => line.child(div().flex_1().min_w_0().text_color(rgb(texts.body)).child(texts.inline("list", &item.text, texts.body))),
                });
            }
            list
        }
        Block::Code { language, code, open: false } if let Some(kind) = diagrams::Kind::of(language.as_deref()) => match diagrams::diagram_el(kind, code, texts, cx) {
            Ok(el) => el,
            Err(error) => {
                let what = if kind == diagrams::Kind::Svg { "The SVG" } else { "Mermaid" };
                code_el(language.as_deref(), code, texts, highlights).child(code_error(format!("{what} could not draw this: {error}")))
            }
        },
        Block::Code { language, code, open: false } if charts::is_chart(language.as_deref()) => match charts::chart_el(code, texts) {
            Ok(el) => el,
            Err(error) => code_el(language.as_deref(), code, texts, highlights).child(code_error(format!("The chart could not draw: {error}"))),
        },
        Block::Code { .. } if is_suggestions(block) => div(),
        Block::Code { language, code, .. } => match diff_fence(language.clone(), code.clone()) {
            Some(lines) => diff_el(language.as_deref(), code, &lines, texts),
            None => code_el(language.as_deref(), code, texts, highlights),
        },
        Block::Quote(t) => div()
            .flex()
            .gap(px(8.))
            .child(div().w(px(2.)).flex_none().bg(gpui::rgba(racks::TEXT_SECONDARY << 8 | 0x80)))
            .child(div().flex_1().min_w_0().text_color(rgb(racks::TEXT_SECONDARY)).child(texts.inline("quote", t, racks::TEXT_SECONDARY))),
        Block::Alert { kind, blocks } => {
            let (label, colour) = match kind.as_str() {
                "tip" => ("Tip", racks::DONE),
                "important" => ("Important", racks::SYNTAX_PROPERTY),
                "warning" => ("Warning", racks::NEEDS_YOU),
                "caution" => ("Caution", racks::STOPPED),
                _ => ("Note", racks::ACCENT),
            };
            div()
                .flex()
                .gap(px(10.))
                .child(div().w(px(3.)).flex_none().rounded(px(1.5)).bg(rgb(colour)))
                .child(
                    div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).py(px(2.))
                        .child(div().font_weight(FontWeight::BOLD).text_color(rgb(colour)).child(label))
                        .child(blocks_el(blocks, texts, highlights, cx)),
                )
        }
        Block::Table { header, rows } => {
            let size = texts.look.size;
            let columns = header.len().max(rows.iter().map(Vec::len).max().unwrap_or(0));
            // Every row gives a column the same room: what its longest cell asks for, down to its
            // longest word when the table is wider than the column.
            let rooms: Vec<(f32, f32)> = (0..columns).map(|k| {
                let cells = || std::iter::once(header).chain(rows).filter_map(|r| r.get(k));
                let chars = |s: &str| s.chars().count() as f32 * size * 0.56;
                let chip = |t: &Text| if t.runs.iter().any(|r| r.mark.badge.is_some()) { 18. } else { 0. };
                let whole = cells().map(|t| chars(&t.text) + chip(t)).fold(0., f32::max);
                let word = cells().map(|t| {
                    if whole_badge(t).is_some() { chars(&t.text) + chip(t) } else { t.text.split_whitespace().map(chars).fold(0., f32::max) }
                }).fold(0., f32::max);
                (whole.min(size * 40.) + CELL_GAP, word.min(size * 12.) + CELL_GAP)
            }).collect();
            let count = rows.len();
            let mut table = div().flex().flex_col().min_w_full().line_height(relative(1.5));
            for (n, r) in std::iter::once(header).chain(rows.iter()).enumerate() {
                let mut row = div().flex().when(n < count, |d| d.border_b_1().border_color(rgb(TABLE_RULE)));
                for (k, (room, least)) in rooms.iter().enumerate() {
                    let colour = if n == 0 { texts.look.bold_colour() } else { texts.body };
                    let cell = div().flex_grow(1.).flex_shrink(1.).flex_basis(px(*room)).min_w(px(*least)).py(px(10.)).when(k + 1 < columns, |c| c.pr(px(CELL_GAP))).when(n == 0, |c| c.font_weight(FontWeight(texts.look.bold_weight))).text_color(rgb(colour));
                    row = row.child(match r.get(k) {
                        Some(t) => match whole_badge(t) {
                            Some(color) => cell.child(div().flex().child(crate::tags::badge_el(&Text { text: t.text.trim().to_owned(), runs: vec![] }, color, texts))),
                            None => cell.child(texts.inline("table", t, colour)),
                        },
                        None => cell,
                    });
                }
                table = table.child(row);
            }
            let id = format!("table-{}-{}-{}", texts.agent, texts.row, texts.next);
            div().child(sideways(id, table))
        }
        Block::Tags { wide, narrow } => crate::tags::column(if texts.narrow { narrow } else { wide }, 8., wheel_chat::tags::TagAlign::Start, texts, highlights, cx),
        Block::Rule => div().h(px(1.)).bg(rgb(racks::LINE_HAIRLINE)),
        Block::Image { src, alt } => image_el(src, alt, texts),
    }
}

/// The space right of a table's cell.
const CELL_GAP: f32 = 16.;

/// The colour of the one chip a cell is, if it is only that.
fn whole_badge(t: &Text) -> Option<wheel_chat::tags::TagColor> {
    match &t.runs[..] {
        [run] if t.text[..run.range.start].trim().is_empty() && t.text[run.range.end..].trim().is_empty() => run.mark.badge,
        _ => None,
    }
}

/// Why a fence drew as its source, under the source in the block.
fn math_el(tex: &str, texts: &mut Texts) -> gpui::Div {
    let source = format!("$${tex}$$");
    let drawn = texts.diagrams.formulas.draw(tex, true, texts.body, texts.look.size * 1.15);
    texts.diagrams.formulas.show(&texts.agent, tex, true, drawn.as_ref().map(|f| (f.width, f.height)).map_err(String::as_str));
    match drawn {
        Ok(f) => {
            let picture = div().py_1().flex().justify_center().child(gpui::img(gpui::ImageSource::Render(f.image.clone())).w(px(f.width)).h(px(f.height)).max_w_full().object_fit(gpui::ObjectFit::Contain));
            texts.hidden(&source, picture)
        }
        Err(error) => div().child(texts.styled("code", &source, &[], texts.body, None, false)).child(code_error(format!("This formula could not be typeset: {error}"))),
    }
}

fn code_error(reason: String) -> gpui::Div {
    div().px(px(12.)).pb(px(8.)).text_size(px(meta_size())).text_color(rgb(racks::STOPPED)).child(reason)
}

/// The size times, counts and a code block's language are set in.
fn meta_size() -> f32 {
    (METRICS.size - METRICS.meta_step) as f32
}

/// A code block's frame: a code mark and its language, `toggle` and a copy icon that copies
/// `copied` on a line over `body`, on the code theme's ground with rounded corners.
pub fn code_frame(label: &str, copied: String, id: String, toggle: Option<gpui::AnyElement>, body: gpui::Div, texts: &Texts) -> gpui::Div {
    let icon = symbol(texts.symbols, texts.raster, "copy", CODE_ICON, CODE_DIM).unwrap_or_else(|| div().child("Copy").into_any_element());
    let label = if label.is_empty() { "Plain text" } else { label };
    div()
        .rounded(px(12.))
        .bg(rgb(CODE_BG))
        .border_1()
        .border_color(rgb(design::DARK.line))
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            div().pt(px(7.)).pl(px(14.)).pr(px(8.)).flex().items_center().text_size(rems(13. / 16.)).line_height(relative(1.2)).text_color(rgb(design::DARK.text))
                .child(div().flex_1().min_w_0().flex().items_center().gap(px(8.)).children(symbol(texts.symbols, texts.raster, "code-xml", CODE_ICON, design::DARK.text)).child(label.to_owned()))
                .children(toggle)
                .child(code_button(id).tooltip(wheel_plugin_view::tooltip::tip("Copy this code block")).child(icon).on_mouse_down(MouseButton::Left, move |_, _, cx: &mut App| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    cx.stop_propagation();
                })),
        )
        .child(body)
}

/// The size of the icons over a code block.
const CODE_ICON: f32 = 14.;

/// A button over a code block: an icon in a 28 pt square that fills on hover.
pub fn code_button(id: String) -> gpui::Stateful<gpui::Div> {
    div().id(gpui::ElementId::Name(id.into())).relative().flex_none().size(px(28.)).flex().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|s| s.bg(rgb(design::DARK.hover)))
}

/// The button that wraps the long lines of the code at `place`, or lets them run on, and which it is now.
fn wrap_button(place: Place, texts: &Texts) -> (gpui::AnyElement, bool) {
    let on = texts.look.code_wrap != texts.wraps.pressed.borrow().contains(&place);
    let icon = symbol(texts.symbols, texts.raster, "wrap-text", CODE_ICON, if on { design::DARK.accent_text } else { CODE_DIM }).unwrap_or_else(|| div().child("Wrap").into_any_element());
    let (wraps, painted) = (texts.wraps.clone(), place.clone());
    let (buttons, scope) = (texts.wraps.buttons.clone(), texts.wraps.buttons.scope());
    let button = code_button(format!("wrap-{}-{}-{}", place.0, place.1, place.2))
        .tooltip(wheel_plugin_view::tooltip::tip(if on { "Stop wrapping lines" } else { "Wrap lines" }))
        .child(icon)
        .child(canvas(move |b, _, _| {
            let middle = b.center();
            buttons.push(&scope, (painted, (f32::from(middle.x), f32::from(middle.y))));
        }, |_, _, _, _| ()).absolute().size_full())
        .on_mouse_down(MouseButton::Left, move |_, window, cx: &mut App| {
            cx.stop_propagation();
            let mut pressed = wraps.pressed.borrow_mut();
            if !pressed.remove(&place) {
                pressed.insert(place.clone());
            }
            window.refresh();
        });
    (button.into_any_element(), on)
}

/// `text`, code already styled, in the block's type: its long lines wrapping, or scrolling sideways.
fn code_body(id: String, wrap: bool, text: gpui::Div) -> gpui::Div {
    let set = div().font_family(MONO).text_size(px(METRICS.code_size as f32)).line_height(relative(1.5));
    if wrap {
        return set.child(div().px(px(14.)).pt(px(6.)).pb(px(12.)).child(text));
    }
    let lines = div().min_w_full().flex_none().px(px(14.)).pt(px(6.)).pb(px(12.)).whitespace_nowrap().child(text);
    set.child(sideways(id, lines))
}

/// `content` in a box that scrolls sideways when it is wider, leaving an up or down scroll to the
/// conversation.
fn sideways(id: String, content: gpui::Div) -> gpui::Stateful<gpui::Div> {
    let mut scroller = div().id(gpui::ElementId::Name(id.into())).w_full().flex().overflow_x_scroll().child(content);
    scroller.style().restrict_scroll_to_axis = Some(true);
    scroller
}

/// A fenced code block: its language, wrap and copy buttons over the highlighted code.
pub fn code_el(language: Option<&str>, code: &str, texts: &mut Texts, highlights: &Highlights) -> gpui::Div {
    let key = (language.unwrap_or_default().to_owned(), code.to_owned());
    let runs = {
        let mut cache = highlights.borrow_mut();
        if cache.len() > 256 {
            cache.clear();
        }
        cache.entry(key).or_insert_with(|| markdown::highlight(language, code).map(Rc::new)).clone()
    };
    let highlighted = runs.as_ref().is_some_and(|r| !r.is_empty());
    let place = (texts.agent.clone(), texts.row, texts.next);
    let id = format!("copy-{}-{}-{}", place.0, place.1, place.2);
    let (button, wrap) = wrap_button(place, texts);
    let body = texts.styled("code", code, runs.as_deref().map(Vec::as_slice).unwrap_or(&[]), CODE_PLAIN, language, highlighted);
    code_frame(language.unwrap_or_default(), code.to_owned(), id.clone(), Some(button), code_body(format!("scroll-{id}"), wrap, body), texts)
}

/// A diff fence: its code with added and removed lines on tinted rows, file headers bold and
/// dimmed, hunk lines dimmed. One text, so a selection across it copies the diff as written.
fn diff_el(language: Option<&str>, code: &str, lines: &[DiffFenceLine], texts: &mut Texts) -> gpui::Div {
    let mut runs = vec![];
    let mut rows = vec![];
    let mut at = 0;
    for line in lines {
        let range = at..at + line.text.len();
        at = range.end + 1;
        match line.kind {
            DiffFenceKind::Added => rows.push((range, ADDED_ROW)),
            DiffFenceKind::Removed => rows.push((range, REMOVED_ROW)),
            DiffFenceKind::File => runs.push(Run { range, mark: Mark { bold: true, color: Some(CODE_DIM), ..Mark::default() } }),
            DiffFenceKind::Hunk => runs.push(Run { range, mark: Mark { color: Some(CODE_DIM), ..Mark::default() } }),
            DiffFenceKind::Context => {}
        }
    }
    let place = (texts.agent.clone(), texts.row, texts.next);
    let id = format!("copy-{}-{}-{}", place.0, place.1, place.2);
    let (button, wrap) = wrap_button(place, texts);
    let text = texts.styled("code", code, &runs, CODE_PLAIN, language, false);
    let layout = texts.last_layout.clone();
    let tints = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let Some(layout) = &layout else { return };
            for (range, rgba) in &rows {
                let (Some(top), Some(end)) = (layout.position_for_index(range.start), layout.position_for_index(range.end)) else { continue };
                let row = gpui::Bounds::from_corners(gpui::point(bounds.left(), top.y), gpui::point(bounds.right(), end.y + layout.line_height()));
                window.paint_quad(gpui::fill(row, gpui::rgba(*rgba)));
            }
        },
    )
    .absolute()
    .size_full();
    let body = code_body(format!("scroll-{id}"), wrap, text).relative();
    let body = div().relative().child(tints).child(body);
    code_frame(language.unwrap_or_default(), code.to_owned(), id, Some(button), body, texts)
}

/// What starts the address of a web image's placeholder; a press on it loads the image.
pub const LOAD_IMAGE: &str = "wheel-load-image:";

/// The element a reply's image draws: the picture, a press on it opening it in the pane's
/// lightbox or, with a key held, the file through the client, or a line saying why there is none. A web image is a line to click before anything is
/// fetched; with `chat.images.inline` off every image is a link.
pub fn image_el(src: &str, alt: &str, texts: &mut Texts) -> gpui::Div {
    let file = file_of(src);
    if !texts.look.images_inline {
        let text = if alt.is_empty() { file.clone().unwrap_or_else(|| src.to_owned()) } else { alt.to_owned() };
        let address = match file {
            // A file address names an absolute path, so a relative one is joined here.
            Some(path) => Target::File { path: in_dir(Some(&texts.dir), path), line: None }.address(),
            None => src.to_owned(),
        };
        return link_line(text, address, texts);
    }
    let load = match file {
        Some(path) => texts.images.shown(&texts.agent, texts.row, &texts.dir, &path),
        // A file preview and an earlier conversation take no clicks on their text.
        None if is_web(src) && !texts.agent.starts_with("files:") && !texts.agent.contains('~') => match texts.images.web(&texts.agent, texts.row, &texts.dir, src) {
            Some(load) => load,
            None => {
                let host = src.split('/').nth(2).unwrap_or(src);
                let kind = if is_video(src) { "video" } else { "image" };
                let text = if alt.is_empty() { format!("Load {kind} from {host}") } else { format!("Load {kind} {alt} from {host}") };
                return link_line(text, format!("{LOAD_IMAGE}{src}"), texts);
            }
        },
        None => return link_line(if alt.is_empty() { src.to_owned() } else { alt.to_owned() }, src.to_owned(), texts),
    };
    match load {
        Load::Loaded { path: full, image, width, height, .. } => {
            let (w, h) = fitted(width, height, texts.look.image_max_height);
            // GPUI plays an animated picture only when it has an id; naming the picture keeps its frame number from outliving it.
            let playing = gpui::ElementId::Name(format!("picture-{}", image.id).into());
            let address = if is_web(src) { src.to_owned() } else { Target::File { path: full, line: None }.address() };
            let (agent, open) = (texts.agent.clone(), texts.open_link.clone());
            let (lightbox, pane) = (texts.diagrams.lightbox.clone(), texts.pictures.scope());
            let shown = (source(image.clone()), (width as f32, height as f32), if alt.is_empty() { src.to_owned() } else { alt.to_owned() });
            let video = is_video(src);
            let picture = div().relative().child(
                div()
                    .id(gpui::ElementId::Name(format!("chat-image-{}-{}-{src}", texts.agent, texts.row).into()))
                    .cursor_pointer()
                    .when(!alt.is_empty(), |d| d.tooltip(wheel_plugin_view::tooltip::tip(alt)))
                    .child(gpui::img(source(image)).id(playing).w(px(w)).h(px(h)).max_w_full().object_fit(gpui::ObjectFit::Contain))
                    .on_mouse_down(MouseButton::Left, move |e: &gpui::MouseDownEvent, window, cx| {
                        let m = &e.modifiers;
                        // A plain press opens the lightbox, and reaches the pane, which takes focus for Esc;
                        // with a key held it opens the file as a link does.
                        if !video && lightbox.draws(&pane) && !(m.platform || m.shift || m.alt || m.control) {
                            lightbox.show(&pane, shown.0.clone(), shown.1, &shown.2);
                            window.refresh();
                        } else {
                            cx.stop_propagation();
                            open(&agent, &address, Held { command: m.platform, shift: m.shift, option: m.alt, control: m.control }, window, cx);
                        }
                    })
                    .when(video, |d| d.relative().w(px(w)).max_w_full().child(play_mark())),
            );
            texts.hidden(src, picture)
        }
        Load::Failed { error, .. } => texts.hidden(src, div().text_xs().text_color(rgb(racks::TEXT_SECONDARY)).child(format!("\u{1F5BC} {error}"))),
        Load::Waiting => texts.hidden(src, div().text_xs().text_color(rgb(racks::TEXT_TERTIARY)).child(if alt.is_empty() { "Loading image\u{2026}".to_owned() } else { format!("Loading {alt}\u{2026}") })),
    }
}


/// The mark over a video's first frame.
fn play_mark() -> gpui::Div {
    div().absolute().top_0().left_0().size_full().flex().items_center().justify_center().child(
        div().size(px(44.)).rounded_full().bg(gpui::rgba(0x0000008c)).flex().items_center().justify_center().text_color(rgb(0xffffff)).text_lg().child("\u{25B6}\u{FE0E}"),
    )
}

fn link_line(text: String, address: String, texts: &mut Texts) -> gpui::Div {
    let runs = vec![Run { range: 0..text.len(), mark: Mark { link: Some(address), ..Mark::default() } }];
    div().child(texts.styled("reply", &text, &runs, racks::TEXT_PRIMARY, None, false))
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
    fn spacing_matches_wheelui() {
        let half = line_spacing(METRICS.size, METRICS.line_height) as f32 / 2.;
        let p = Block::Paragraph(Text::default());
        let code = Block::Code { language: None, code: String::new(), open: false };
        // Two paragraphs sit `chat.paragraph_spacing` apart past their line boxes.
        assert!((gap_between(&spacing_of(&p, ChatType::default()), &spacing_of(&p, ChatType::default()), half) - METRICS.paragraph_spacing as f32).abs() < 0.01);
        // A code block sits `code.block.spacing` under the text's glyphs.
        assert!((gap_between(&spacing_of(&p, ChatType::default()), &spacing_of(&code, ChatType::default()), half) - (METRICS.code_block_spacing as f32 - half)).abs() < 0.01);
    }

    #[test]
    fn code_ranges_merge_touching_runs() {
        let code = |r: Range<usize>, bold: bool| Run { range: r, mark: Mark { code: true, bold, ..Mark::default() } };
        assert_eq!(code_ranges(&[code(2..4, false), code(4..6, true), code(8..9, false)]), vec![2..6, 8..9]);
    }
}
