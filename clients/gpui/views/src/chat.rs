//! An agent transcript's texts and reply blocks as WheelUI's `ChatRich` draws them: paragraphs,
//! headings, lists, code with its language and Copy, quotes, tables, rules, pictures, Mermaid
//! diagrams and charts, and the person's message bubble. Each text is recorded in `drawn` when it
//! paints, so a client can map a point to a byte (selection, links). A press on a picture goes to
//! the client through `Texts::open_link`.
use crate::{charts, diagrams};
pub use crate::reply_text::{KeptRow, Prepared, ReplyText, hover_times};
use crate::reply_text::Links;
use gpui::{
    rems,
    App, ClipboardItem, FontWeight, InteractiveElement as _, MouseButton, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, TextLayout, Window, canvas, div, prelude::FluentBuilder as _, px, relative, rgb, IntoElement as _,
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
    pub text: gpui::SharedString,
    /// The links in `text`: (byte range, address).
    pub links: Links,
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
    /// The pane this is in, whose lightbox opens its pictures.
    pub pane: String,
    pub row: usize,
    pub next: usize,
    pub selection: Option<&'a Selection>,
    /// The hovered link in this row: (block, byte range).
    pub hover: Option<(usize, Range<usize>)>,
    pub drawn: &'a Rc<Scoped<Drawn>>,
    pub pictures: &'a Rc<Scoped<Picture>>,
    /// What was prepared of the row when it drew before, taken out of the client's store while it draws.
    pub kept: Option<KeptRow>,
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
    /// recorded in `drawn` when it is placed: a list builds some rows only to measure them,
    /// and those are never placed.
    pub fn styled(&mut self, kind: &'static str, text: &str, runs: &[Run], base: u32, language: Option<&str>, highlighted: bool) -> ReplyText {
        let block = self.next;
        self.next += 1;
        let kept = self.kept.as_ref().and_then(|row| row.texts.get(block)).filter(|t| t.made_from(text, runs, base, self.look)).cloned();
        let text = kept.unwrap_or_else(|| Rc::new(self.prepare(text, runs, base)));
        if let Some(row) = &mut self.kept {
            row.keep(block, text.clone());
        }
        let selected = self.selection.and_then(|s| s.slice(self.row, block, text.text.len()));
        let hovered = self.hover.as_ref().filter(|(b, _)| *b == block).map(|(_, r)| r.clone());
        let el = ReplyText::new(format!("{}-{}-{block}", self.agent, self.row), text.clone(), selected, hovered, std::mem::take(&mut self.overlays));
        self.last_layout = Some(el.layout().clone());
        let entry = Drawn { agent: self.agent.clone(), row: self.row, block, kind, language: language.map(str::to_owned), highlighted, text: text.text.clone(), links: text.links.clone(), layout: el.layout().clone() };
        el.recorded(self.drawn, entry)
    }
    /// A plain text with the links `find` finds in it, looked for once while the row stays as it is.
    pub fn linked(&mut self, kind: &'static str, text: &str, base: u32, find: impl Fn(&str) -> Text) -> ReplyText {
        let text = match &mut self.kept {
            Some(row) => row.linked(text, find),
            None => Rc::new(find(text)),
        };
        self.inline(kind, &text, base)
    }
    fn prepare(&self, text: &str, runs: &[Run], base: u32) -> Prepared {
        // Room for each inline formula that typesets; its picture is painted over it.
        let (size, line, family) = (self.look.size, self.look.size * self.look.line_height as f32, self.look.family);
        let (formulas, agent) = (&self.diagrams.formulas, &self.agent);
        Prepared::new(text, runs, base, self.look, |tex| {
            let drawn = formulas.draw(tex, false, base, size);
            formulas.show(agent, tex, false, drawn.as_ref().map(|f| (f.width, f.height)).map_err(String::as_str));
            let formula = drawn.ok()?;
            // A tall one shrinks to the line.
            let scale = (line / formula.height).min(1.);
            let spaces = (formula.width * scale / formulas.space(family, size)).ceil() as usize;
            Some((formula, scale, spaces.max(1)))
        })
    }
    /// The source of a block drawn as a picture: it takes a block's place in the row, so a
    /// selection across it copies it. Returns `picture`, tinted while it is selected.
    pub fn hidden(&mut self, source: &str, picture: gpui::Div) -> gpui::Div {
        let selected = self.selection.and_then(|s| s.slice(self.row, self.next, source.len())).is_some();
        let (agent, row, block, len) = (self.agent.clone(), self.row, self.next, source.len());
        self.next += 1;
        if let Some(row) = &mut self.kept {
            row.keep(block, Rc::new(Prepared::source(source)));
        }
        let (pictures, scope) = (self.pictures.clone(), self.pictures.scope());
        div()
            .relative()
            .child(picture)
            .when(selected, |d| d.child(div().absolute().inset_0().bg(gpui::rgba(SELECTION << 8 | 0x80))))
            .child(canvas(move |bounds, _, _| pictures.push(&scope, Picture { agent, row, block, len, bounds }), |_, _, _, _| ()).absolute().top_0().left_0().size_full())
    }
    pub fn inline(&mut self, kind: &'static str, text: &Text, base: u32) -> ReplyText {
        self.styled(kind, &text.text, &text.runs, base, None, false)
    }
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
    let mut col = div().line_height(relative(look.line_height as f32)).text_color(rgb(racks::TEXT_PRIMARY));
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
            let mut list = div();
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
fn code_body(id: String, wrap: bool, text: ReplyText) -> gpui::Div {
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
        // A file preview takes no clicks on their text.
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
            let (lightbox, pane) = (texts.diagrams.lightbox.clone(), texts.pane.clone());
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
    fn spacing_matches_wheelui() {
        let half = line_spacing(METRICS.size, METRICS.line_height) as f32 / 2.;
        let p = Block::Paragraph(Text::default());
        let code = Block::Code { language: None, code: String::new(), open: false };
        // Two paragraphs sit `chat.paragraph_spacing` apart past their line boxes.
        assert!((gap_between(&spacing_of(&p, ChatType::default()), &spacing_of(&p, ChatType::default()), half) - METRICS.paragraph_spacing as f32).abs() < 0.01);
        // A code block sits `code.block.spacing` under the text's glyphs.
        assert!((gap_between(&spacing_of(&p, ChatType::default()), &spacing_of(&code, ChatType::default()), half) - (METRICS.code_block_spacing as f32 - half)).abs() < 0.01);
    }
}
