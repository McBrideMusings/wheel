//! An agent transcript's texts and reply blocks as WheelUI's `ChatRich` draws them: paragraphs,
//! headings, lists, code with its language and Copy, quotes, tables, rules, pictures, Mermaid
//! diagrams and charts, and the person's message bubble. Each text is recorded in `drawn` when it
//! paints, so a client can map a point to a byte (selection, links). A press on a picture goes to
//! the client through `Texts::open_link`.
use crate::{charts, diagrams};
use gpui::{
    App, ClipboardItem, FontStyle, FontWeight, HighlightStyle, InteractiveElement as _, MouseButton, ParentElement as _, StatefulInteractiveElement as _, StrikethroughStyle,
    Styled as _, StyledImage as _, StyledText, TextLayout, UnderlineStyle, Window, canvas, div, prelude::FluentBuilder as _, px, rgb,
};
use std::{cell::RefCell, collections::HashMap, ops::Range, rc::Rc};
use wheel_gpui_core::{
    chat_links::{Held, Target},
    markdown::{self, Block, Mark, Run, Text},
    racks,
};
use wheel_plugin_view::{
    Scoped,
    images::{ImageState, Load, file_of, fitted, source},
};

/// Code blocks' highlight runs, by (language, code).
pub type Highlights = RefCell<HashMap<(String, String), Option<Rc<Vec<Run>>>>>;

/// The background of selected text.
pub const SELECTION: u32 = racks::SELECT_NAVY;
/// A transcript link, the one under the pointer, and a file link's chip ground.
pub const LINK: u32 = racks::ACCENT;
pub const LINK_HOVER: u32 = racks::CODE_CHIP_TEXT;
pub const FILE_CHIP: u32 = racks::CODE_CHIP_BG;
/// The code block's ground and its header's.
pub const CODE_BG: u32 = racks::SURFACE_CODE;
pub const CODE_HEADER: u32 = racks::SURFACE_CONTROL;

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
}
impl Texts<'_> {
    /// A text with `runs` already flat; `base` is its colour where no run says otherwise. It is
    /// recorded in `drawn` when it is painted: a list builds some rows only to measure them,
    /// and those are never painted.
    pub fn styled(&mut self, kind: &'static str, text: &str, runs: &[Run], base: u32, language: Option<&str>, highlighted: bool) -> gpui::Div {
        let block = self.next;
        self.next += 1;
        let selected = self.selection.and_then(|s| s.slice(self.row, block, text.len()));
        let mut highlights = highlight_runs(text, runs, selected, base);
        if let Some((_, lit)) = self.hover.as_ref().filter(|(b, _)| *b == block) {
            for (r, style) in &mut highlights {
                if r.start >= lit.start && r.end <= lit.end {
                    style.color = Some(rgb(LINK_HOVER).into());
                    style.underline = Some(UnderlineStyle { thickness: px(2.), color: None, wavy: false });
                }
            }
        }
        let styled = StyledText::new(text.to_owned()).with_highlights(highlights);
        if let Some(kept) = &mut self.kept {
            kept.push(text.to_owned());
        }
        let entry = Drawn { agent: self.agent.clone(), row: self.row, block, kind, language: language.map(str::to_owned), highlighted, text: text.to_owned(), links: wheel_gpui_core::chat_links::links_of(runs), layout: styled.layout().clone() };
        let (drawn, scope) = (self.drawn.clone(), self.drawn.scope());
        div().relative().child(styled).child(canvas(move |_, _, _| drawn.push(&scope, entry), |_, _, _, _| ()).absolute().size_0())
    }
    pub fn inline(&mut self, kind: &'static str, text: &Text, base: u32) -> gpui::Div {
        self.styled(kind, &text.text, &text.runs, base, None, false)
    }
}

/// GPUI highlight runs for `text`: the marks' styles, with the selection's background laid over
/// `selected`. Ranges come out sorted and disjoint, as `StyledText` needs.
pub fn highlight_runs(text: &str, runs: &[Run], selected: Option<Range<usize>>, base: u32) -> Vec<(Range<usize>, HighlightStyle)> {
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
    markdown::flatten(&all).into_iter().map(|r| (r.range, style_of(&r.mark, base))).collect()
}

fn style_of(mark: &Mark, base: u32) -> HighlightStyle {
    let mut style = HighlightStyle { color: Some(rgb(mark.color.unwrap_or(if mark.code { racks::CODE_CHIP_TEXT } else { base })).into()), ..HighlightStyle::default() };
    if mark.bold {
        style.font_weight = Some(FontWeight::BOLD);
    }
    if mark.italic {
        style.font_style = Some(FontStyle::Italic);
    }
    if mark.code {
        style.background_color = Some(rgb(racks::CODE_CHIP_BG).into());
    }
    if let Some(link) = &mark.link {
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

/// A message the person sent: a card at the transcript's right, at most 78% of its width (D-Main).
pub fn user_bubble(text: gpui::Div) -> gpui::Div {
    div().max_w(gpui::relative(0.78)).px(px(12.)).py(px(7.)).rounded(px(14.)).bg(rgb(racks::SURFACE_CARD)).text_color(rgb(racks::TEXT_PRIMARY)).child(text)
}

/// One block of a reply, drawn as WheelUI's `ChatRich` does.
pub fn block_el(block: &Block, texts: &mut Texts, highlights: &Highlights, cx: &mut App) -> gpui::Div {
    match block {
        Block::Paragraph(t) => div().child(texts.inline("reply", t, racks::TEXT_PRIMARY)),
        Block::Heading { level, text: t } => {
            let h = div().font_weight(FontWeight::BOLD).child(texts.inline("heading", t, racks::TEXT_PRIMARY));
            match level {
                1 => h.text_lg(),
                2 => h.text_base(),
                _ => h.text_sm(),
            }
        }
        Block::List(items) => {
            let mut list = div().flex().flex_col();
            for item in items {
                let line = div().flex().gap_1().pl(px(16. * item.depth as f32)).child(div().w(px(20.)).flex_none().text_color(rgb(racks::TEXT_SECONDARY)).child(item.marker.clone()));
                list = list.child(match &item.block {
                    Some(b) => line.child(div().flex_1().min_w_0().child(block_el(b, texts, highlights, cx))),
                    None => line.child(div().flex_1().min_w_0().child(texts.inline("list", &item.text, racks::TEXT_PRIMARY))),
                });
            }
            list
        }
        Block::Code { language, code, open: false } if diagrams::is_mermaid(language.as_deref()) => match diagrams::diagram_el(code, texts, cx) {
            Ok(el) => el,
            Err(error) => div()
                .flex()
                .flex_col()
                .gap_1()
                .child(code_el(language.as_deref(), code, texts, highlights))
                .child(div().text_xs().text_color(rgb(racks::STOPPED)).child(format!("Mermaid could not draw this: {error}"))),
        },
        Block::Code { language, code, open: false } if charts::is_chart(language.as_deref()) => match charts::chart_el(code, texts) {
            Ok(el) => el,
            Err(error) => div()
                .flex()
                .flex_col()
                .gap_1()
                .child(code_el(language.as_deref(), code, texts, highlights))
                .child(div().text_xs().text_color(rgb(racks::STOPPED)).child(format!("The chart could not draw: {error}"))),
        },
        // A reply's suggested replies are chips, never part of the reply.
        Block::Code { language, .. } if language.as_deref().is_some_and(|l| l.trim().eq_ignore_ascii_case("suggestions")) => div(),
        Block::Code { language, code, .. } => code_el(language.as_deref(), code, texts, highlights),
        Block::Quote(t) => div().pl_2().border_l_2().border_color(rgb(racks::MENU_BORDER)).text_color(rgb(racks::TEXT_SECONDARY)).child(texts.inline("quote", t, racks::TEXT_SECONDARY)),
        Block::Table { header, rows } => {
            let cell = |texts: &mut Texts, t: &Text, bold: bool| {
                let c = div().flex_1().min_w_0().px_1().py_0p5().border_1().border_color(rgb(racks::LINE_HAIRLINE)).child(texts.inline("table", t, racks::TEXT_PRIMARY));
                if bold { c.font_weight(FontWeight::BOLD).bg(rgb(racks::SURFACE_CONTROL)) } else { c }
            };
            let mut table = div().flex().flex_col();
            let mut head = div().flex();
            for h in header {
                head = head.child(cell(texts, h, true));
            }
            table = table.child(head);
            for r in rows {
                let mut line = div().flex();
                for c in r {
                    line = line.child(cell(texts, c, false));
                }
                table = table.child(line);
            }
            table
        }
        Block::Rule => div().h(px(1.)).bg(rgb(racks::LINE_HAIRLINE)),
        Block::Image { src, alt } => image_el(src, alt, texts),
    }
}

/// A code block's frame: its language (`label`) and a Copy that copies `copied`, over `body`.
pub fn code_frame(label: &str, copied: String, id: String, body: gpui::Div) -> gpui::Div {
    div()
        .rounded_sm()
        .bg(rgb(CODE_BG))
        .border_1()
        .border_color(rgb(racks::LINE_HAIRLINE))
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            div().h(px(20.)).px_2().flex().items_center().justify_between().bg(rgb(CODE_HEADER)).text_xs().text_color(rgb(racks::TEXT_SECONDARY)).child(label.to_owned()).child(
                div().id(gpui::ElementId::Name(id.into())).px_1().rounded_sm().cursor_pointer().bg(rgb(racks::SURFACE_RAISED)).child("Copy").on_mouse_down(MouseButton::Left, move |_, _, cx: &mut App| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    cx.stop_propagation();
                }),
            ),
        )
        .child(body)
}

/// A fenced code block: its language and Copy over the highlighted code.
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
    let id = format!("copy-{}-{}", texts.row, texts.next);
    let body = texts.styled("code", code, runs.as_deref().map(Vec::as_slice).unwrap_or(&[]), racks::TEXT_PRIMARY, language, highlighted);
    code_frame(language.unwrap_or("code"), code.to_owned(), id, div().p_2().font_family("Menlo").text_xs().child(body))
}

/// The element a reply's image draws: the picture, a press on it opening the file through the
/// client, or a line saying why there is none. A web image is its alt text linked to its page.
pub fn image_el(src: &str, alt: &str, texts: &mut Texts) -> gpui::Div {
    let Some(path) = file_of(src) else {
        let text = if alt.is_empty() { src.to_owned() } else { alt.to_owned() };
        let runs = vec![Run { range: 0..text.len(), mark: Mark { link: Some(src.to_owned()), ..Mark::default() } }];
        return div().child(texts.styled("reply", &text, &runs, racks::TEXT_PRIMARY, None, false));
    };
    match texts.images.shown(&texts.agent, texts.row, &texts.dir, &path) {
        Load::Loaded { path: full, image, width, height, .. } => {
            let (w, h) = fitted(width, height);
            let (agent, address, open) = (texts.agent.clone(), Target::File { path: full, line: None }.address(), texts.open_link.clone());
            div().child(
                div()
                    .id(gpui::ElementId::Name(format!("chat-image-{}-{}-{src}", texts.agent, texts.row).into()))
                    .cursor_pointer()
                    .when(!alt.is_empty(), |d| d.tooltip(wheel_plugin_view::tooltip::tip(alt)))
                    .child(gpui::img(source(image)).w(px(w)).h(px(h)).max_w_full().object_fit(gpui::ObjectFit::Contain))
                    .on_mouse_down(MouseButton::Left, move |e: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        let m = &e.modifiers;
                        open(&agent, &address, Held { command: m.platform, shift: m.shift, option: m.alt, control: m.control }, window, cx);
                    }),
            )
        }
        Load::Failed { error, .. } => div().text_xs().text_color(rgb(racks::TEXT_SECONDARY)).child(format!("\u{1F5BC} {error}")),
        Load::Waiting => div().text_xs().text_color(rgb(racks::TEXT_TERTIARY)).child(if alt.is_empty() { "Loading image\u{2026}".to_owned() } else { format!("Loading {alt}\u{2026}") }),
    }
}

