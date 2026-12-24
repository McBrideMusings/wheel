//! A reply's Markdown as the rows the transcript draws, the port of WheelUI's `ChatRich.swift`
//! and `CodeBlocks.swift`: headings, emphasis, lists, links, inline code, fenced code blocks with
//! a language and syntax colours, quotes and tables. `pulldown-cmark` parses; `syntect` colours a
//! fenced block whose language it knows. The view maps `Mark`s to GPUI highlight runs.
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::{ops::Range, sync::OnceLock};
use wheel_chat::tags::{self, BoxStyle, TagAlign, TagColor, TagNode, TagText};
use syntect::{easy::HighlightLines, highlighting::ThemeSet, parsing::SyntaxSet, util::LinesWithEndings};

/// One styled stretch of a text block.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Mark {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: Option<String>,
    /// An inline formula's TeX; its text is the formula as written, dollars included.
    pub math: Option<String>,
    /// A syntax colour as 0xRRGGBB.
    pub color: Option<u32>,
    /// A chip of this colour (`<badge>`).
    pub badge: Option<TagColor>,
    /// Inside the pointer selection; the view adds it, never the parser.
    pub selected: bool,
}

/// A run of text with the marks that apply to it, all runs sorted and never overlapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub range: Range<usize>,
    pub mark: Mark,
}

/// A stretch of inline text with its marks.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Text {
    pub text: String,
    pub runs: Vec<Run>,
}

/// One line of a list: an item's own text under its marker, or a block that sits inside an item
/// (a code block, a quote, a table, a trailing paragraph) with no marker of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub depth: usize,
    /// `•`, or `3.` for a numbered item; empty for a line that continues the item above.
    pub marker: String,
    pub text: Text,
    pub block: Option<Box<Block>>,
}

/// A layout tag's node (`wheel_chat::tags`) with its Markdown read.
#[derive(Clone, Debug, PartialEq)]
pub enum TagBlock {
    Box { style: BoxStyle, nodes: Vec<TagBlock> },
    Row { gap: f64, align: TagAlign, justify: TagAlign, nodes: Vec<TagBlock> },
    Grid { columns: u32, gap: f64, nodes: Vec<TagBlock> },
    Divider,
    Icon { name: String, color: Option<TagColor>, size: f64 },
    Badge { label: Text, color: TagColor },
    Text { blocks: Vec<Block>, style: TagText },
}

impl TagBlock {
    fn read(node: TagNode) -> TagBlock {
        let all = |nodes: Vec<TagNode>| nodes.into_iter().map(TagBlock::read).collect();
        match node {
            TagNode::Box { style, nodes } => TagBlock::Box { style, nodes: all(nodes) },
            TagNode::Row { gap, align, justify, nodes } => TagBlock::Row { gap, align, justify, nodes: all(nodes) },
            TagNode::Grid { columns, gap, nodes } => TagBlock::Grid { columns, gap, nodes: all(nodes) },
            TagNode::Divider => TagBlock::Divider,
            TagNode::Icon { name, color, size } => TagBlock::Icon { name, color, size },
            TagNode::Badge { label, color } => TagBlock::Badge { label: Text { text: label, runs: vec![] }, color },
            TagNode::Text { markdown, style } => {
                let mut blocks = parse(&markdown);
                if style.strong {
                    for b in &mut blocks {
                        if let Block::Paragraph(t) = b {
                            t.runs.push(Run { range: 0..t.text.len(), mark: Mark { bold: true, ..Mark::default() } });
                            t.runs = flatten(&t.runs);
                        }
                    }
                }
                TagBlock::Text { blocks, style }
            }
        }
    }

    /// This node with `change` made to each block of Markdown in it.
    pub fn map(&self, change: &mut dyn FnMut(&Block) -> Block) -> TagBlock {
        let mut all = |nodes: &[TagBlock]| nodes.iter().map(|n| n.map(change)).collect::<Vec<_>>();
        match self {
            TagBlock::Box { style, nodes } => TagBlock::Box { style: *style, nodes: all(nodes) },
            TagBlock::Row { gap, align, justify, nodes } => TagBlock::Row { gap: *gap, align: *align, justify: *justify, nodes: all(nodes) },
            TagBlock::Grid { columns, gap, nodes } => TagBlock::Grid { columns: *columns, gap: *gap, nodes: all(nodes) },
            TagBlock::Text { blocks, style } => TagBlock::Text { blocks: blocks.iter().map(change).collect(), style: *style },
            TagBlock::Divider | TagBlock::Icon { .. } | TagBlock::Badge { .. } => self.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Paragraph(Text),
    Heading { level: u8, text: Text },
    List(Vec<Item>),
    /// A fenced or indented code block, `code` without the fence's final newline; `open` when its
    /// fence has not closed yet, as in a reply still streaming.
    Code { language: Option<String>, code: String, open: bool },
    Quote(Text),
    /// A GitHub alert, `kind` one of note, tip, important, warning and caution.
    Alert { kind: String, blocks: Vec<Block> },
    Table { header: Vec<Text>, rows: Vec<Vec<Text>> },
    /// A block of layout tags, as a wide column lays it out and as a narrow one does.
    Tags { wide: Vec<TagBlock>, narrow: Vec<TagBlock> },
    Rule,
    /// A Markdown image on a line of its own, split out of the paragraph it sat in: `src` as
    /// written, `alt` its text. One inside a heading, a quote or a table stays a link.
    Image { src: String, alt: String },
    /// A `$$…$$` formula on lines of its own, `tex` without its dollars.
    Math { tex: String },
}

/// A code block's syntax colours: one run per coloured stretch, by byte range into the code.
/// None when `syntect` knows no syntax for the language.
pub fn highlight(language: Option<&str>, code: &str) -> Option<Vec<Run>> {
    static SETS: OnceLock<(SyntaxSet, ThemeSet)> = OnceLock::new();
    let (syntaxes, themes) = SETS.get_or_init(|| (SyntaxSet::load_defaults_newlines(), ThemeSet::load_defaults()));
    let token = language?.split(|c: char| !c.is_alphanumeric() && c != '+' && c != '#').next().filter(|t| !t.is_empty())?;
    let syntax = syntaxes.find_syntax_by_token(token)?;
    let theme = &themes.themes["base16-ocean.dark"];
    let mut lines = HighlightLines::new(syntax, theme);
    let mut runs = vec![];
    let mut at = 0;
    for line in LinesWithEndings::from(code) {
        for (style, piece) in lines.highlight_line(line, syntaxes).ok()? {
            let range = at..at + piece.len();
            at = range.end;
            let c = style.foreground;
            let color = (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b);
            let trimmed = piece.trim_end_matches('\n');
            if trimmed.is_empty() {
                continue;
            }
            runs.push(Run { range: range.start..range.start + trimmed.len(), mark: Mark { color: Some(color), ..Mark::default() } });
        }
    }
    Some(runs)
}

/// A builder for one `Text`: marks open as a stack and close into runs.
#[derive(Default)]
struct Inline {
    text: Text,
    open: Vec<(usize, Mark)>,
}
impl Inline {
    fn push_str(&mut self, s: &str) {
        self.text.text.push_str(s);
    }
    fn begin(&mut self, mark: Mark) {
        self.open.push((self.text.text.len(), mark));
    }
    fn end(&mut self) {
        if let Some((start, mark)) = self.open.pop() {
            let end = self.text.text.len();
            if end > start {
                self.text.runs.push(Run { range: start..end, mark });
            }
        }
    }
    fn code(&mut self, s: &str) {
        let start = self.text.text.len();
        self.text.text.push_str(s);
        self.text.runs.push(Run { range: start..self.text.text.len(), mark: Mark { code: true, ..Mark::default() } });
    }
    fn math(&mut self, tex: &str, dollars: &str) {
        let start = self.text.text.len();
        self.text.text.push_str(&format!("{dollars}{tex}{dollars}"));
        self.text.runs.push(Run { range: start..self.text.text.len(), mark: Mark { math: Some(tex.to_owned()), ..Mark::default() } });
    }
    fn separate(&mut self) {
        if !self.text.text.is_empty() && !self.text.text.ends_with('\n') {
            self.text.text.push('\n');
        }
    }
    fn finish(mut self) -> Text {
        while !self.open.is_empty() {
            self.end();
        }
        self.text.runs = flatten(&self.text.runs);
        self.text
    }
}

/// Nested runs as sorted, non-overlapping runs: inner marks add to the outer's.
pub fn flatten(runs: &[Run]) -> Vec<Run> {
    let mut edges: Vec<usize> = runs.iter().flat_map(|r| [r.range.start, r.range.end]).collect();
    edges.sort_unstable();
    edges.dedup();
    let mut out: Vec<Run> = vec![];
    for pair in edges.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let mut mark = Mark::default();
        let mut any = false;
        for r in runs.iter().filter(|r| r.range.start <= a && r.range.end >= b) {
            any = true;
            mark.bold |= r.mark.bold;
            mark.italic |= r.mark.italic;
            mark.code |= r.mark.code;
            mark.strike |= r.mark.strike;
            mark.selected |= r.mark.selected;
            mark.badge = mark.badge.or(r.mark.badge);
            if r.mark.math.is_some() {
                mark.math = r.mark.math.clone();
            }
            if r.mark.link.is_some() {
                mark.link = r.mark.link.clone();
            }
            if r.mark.color.is_some() {
                mark.color = r.mark.color;
            }
        }
        if !any {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.range.end == a && last.mark == mark => last.range.end = b,
            _ => out.push(Run { range: a..b, mark }),
        }
    }
    out
}

/// The marker for the next line of the open item: the item's own the first time, then empty.
fn take_marker(lists: &mut [(bool, u64)], marked: &mut [bool]) -> String {
    let Some((ordered, number)) = lists.last_mut() else { return String::new() };
    match marked.last_mut() {
        Some(used) if !*used => {
            *used = true;
            let marker = if *ordered { format!("{number}.") } else { "•".to_owned() };
            *number += 1;
            marker
        }
        _ => String::new(),
    }
}

/// Push the open item's text as a line, if it has any or the item has no line yet.
fn flush_item(inline: &mut Option<Inline>, lists: &mut [(bool, u64)], marked: &mut [bool], items: &mut Vec<Item>) {
    let Some(i) = inline.take() else { return };
    let text = i.finish();
    // Blank text after an image (the space before the next) is no line of its own.
    if text.text.trim().is_empty() && marked.last() == Some(&true) {
        return;
    }
    let marker = take_marker(lists, marked);
    items.push(Item { depth: lists.len().saturating_sub(1), marker, text, block: None });
}

/// A finished block goes into the open list item as a line, else onto the page.
fn emit(block: Block, blocks: &mut Vec<Block>, inline: &mut Option<Inline>, lists: &mut [(bool, u64)], marked: &mut [bool], items: &mut Vec<Item>) {
    if lists.is_empty() {
        blocks.push(block);
    } else {
        flush_item(inline, lists, marked, items);
        let marker = take_marker(lists, marked);
        items.push(Item { depth: lists.len() - 1, marker, text: Text::default(), block: Some(Box::new(block)) });
    }
}

/// `markdown` as blocks.
pub fn parse(markdown: &str) -> Vec<Block> {
    let mut blocks = vec![];
    // The container being filled: a list item, a table cell, a quote or a heading takes the inline
    // text that would otherwise make paragraphs.
    let mut inline: Option<Inline> = None;
    let mut heading: Option<u8> = None;
    let mut quote = 0usize;
    let mut quote_text: Option<Inline> = None;
    let mut lists: Vec<(bool, u64)> = vec![];
    let mut items: Vec<Item> = vec![];
    // One flag per open item: whether its marker has been used by a line already.
    let mut marked: Vec<bool> = vec![];
    let mut code: Option<(Option<String>, String)> = None;
    let mut table: Option<TableBuild> = None;
    // The image being read, (src, alt): its text is its alt, not the paragraph's.
    let mut image: Option<(String, String)> = None;
    let parser = Parser::new_ext(markdown, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_MATH);
    for (event, range) in parser.into_offset_iter() {
        // Inside an image everything is its alt text: words, code and breaks; its marks are dropped.
        if let Some((_, alt)) = &mut image {
            match event {
                Event::End(TagEnd::Image) => {}
                Event::Text(s) | Event::Code(s) => {
                    alt.push_str(&s);
                    continue;
                }
                Event::SoftBreak | Event::HardBreak => {
                    alt.push(' ');
                    continue;
                }
                _ => continue,
            }
        }
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    if quote > 0 && lists.is_empty() && table.is_none() {
                        let q = quote_text.get_or_insert_with(Inline::default);
                        q.separate();
                        inline = None;
                    } else if let Some(i) = &mut inline {
                        i.separate();
                    } else {
                        inline = Some(Inline::default());
                    }
                }
                Tag::Heading { level, .. } => {
                    flush_item(&mut inline, &mut lists, &mut marked, &mut items);
                    heading = Some(match level { HeadingLevel::H1 => 1, HeadingLevel::H2 => 2, HeadingLevel::H3 => 3, HeadingLevel::H4 => 4, HeadingLevel::H5 => 5, HeadingLevel::H6 => 6 });
                    inline = Some(Inline::default());
                }
                Tag::BlockQuote(_) => {
                    flush_item(&mut inline, &mut lists, &mut marked, &mut items);
                    quote += 1;
                    if quote == 1 {
                        quote_text = Some(Inline::default());
                    }
                }
                Tag::CodeBlock(kind) => {
                    flush_item(&mut inline, &mut lists, &mut marked, &mut items);
                    let language = match kind {
                        CodeBlockKind::Fenced(lang) => Some(lang.trim().to_owned()).filter(|l| !l.is_empty()),
                        CodeBlockKind::Indented => None,
                    };
                    code = Some((language, String::new()));
                }
                Tag::List(first) => {
                    // A list opening inside an item ends that item's own text: its nested items follow it.
                    flush_item(&mut inline, &mut lists, &mut marked, &mut items);
                    lists.push((first.is_some(), first.unwrap_or(1)));
                }
                Tag::Item => {
                    inline = Some(Inline::default());
                    marked.push(false);
                }
                Tag::Table(_) => {
                    flush_item(&mut inline, &mut lists, &mut marked, &mut items);
                    table = Some(TableBuild::default());
                }
                Tag::TableRow => {
                    if let Some(t) = &mut table {
                        t.cells.clear();
                    }
                }
                Tag::TableCell => inline = Some(Inline::default()),
                Tag::Emphasis => target(&mut inline, &mut quote_text).begin(Mark { italic: true, ..Mark::default() }),
                Tag::Strong => target(&mut inline, &mut quote_text).begin(Mark { bold: true, ..Mark::default() }),
                Tag::Strikethrough => target(&mut inline, &mut quote_text).begin(Mark { strike: true, ..Mark::default() }),
                Tag::Link { dest_url, .. } => target(&mut inline, &mut quote_text).begin(match tags::badge_color(dest_url.to_string()) {
                    Some(color) => Mark { badge: Some(color), ..Mark::default() },
                    None => Mark { link: Some(dest_url.to_string()), ..Mark::default() },
                }),
                Tag::Image { dest_url, .. } if heading.is_none() && quote == 0 && table.is_none() => {
                    // The text before it ends a paragraph of its own; an item's goes as its line.
                    if let Some(i) = inline.take() {
                        let t = i.finish();
                        if !t.text.trim().is_empty() {
                            if lists.is_empty() {
                                blocks.push(Block::Paragraph(t));
                            } else {
                                inline = Some(Inline { text: t, open: vec![] });
                                flush_item(&mut inline, &mut lists, &mut marked, &mut items);
                            }
                        }
                    }
                    image = Some((dest_url.to_string(), String::new()));
                }
                Tag::Image { dest_url, .. } => target(&mut inline, &mut quote_text).begin(Mark { link: Some(dest_url.to_string()), ..Mark::default() }),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => {
                    if lists.is_empty() && table.is_none() && quote == 0 && heading.is_none()
                        && let Some(i) = inline.take()
                    {
                        // Blank when an image ended it, or only spaces sat between two images.
                        let t = i.finish();
                        if !t.text.trim().is_empty() {
                            blocks.push(Block::Paragraph(t));
                        }
                    }
                }
                TagEnd::Heading(_) => {
                    if let (Some(level), Some(i)) = (heading.take(), inline.take()) {
                        emit(Block::Heading { level, text: i.finish() }, &mut blocks, &mut inline, &mut lists, &mut marked, &mut items);
                    }
                }
                TagEnd::BlockQuote(_) => {
                    quote = quote.saturating_sub(1);
                    if quote == 0 && let Some(q) = quote_text.take() {
                        emit(Block::Quote(q.finish()), &mut blocks, &mut inline, &mut lists, &mut marked, &mut items);
                    }
                }
                TagEnd::CodeBlock => {
                    if let Some((language, mut text)) = code.take() {
                        if text.ends_with('\n') {
                            text.pop();
                        }
                        // Fenced and unclosed: its source's last line is not a fence of its own.
                        let source = markdown[range].trim_end();
                        let fence = source.trim_start().chars().next().filter(|c| *c == '`' || *c == '~');
                        let last = source.rsplit('\n').next().unwrap_or_default().trim();
                        let open = fence.is_some_and(|f| !(source.contains('\n') && last.len() >= 3 && last.chars().all(|c| c == f)));
                        let block = match language.as_deref().and_then(|l| l.strip_prefix(wheel_chat::marks::ALERT_FENCE)) {
                            Some(kind) => Block::Alert { kind: kind.to_owned(), blocks: parse(&text) },
                            None if language.as_deref() == Some(tags::TAGS_FENCE) => {
                                let read = |narrow| tags::reply_tags(text.clone(), narrow).into_iter().map(TagBlock::read).collect();
                                Block::Tags { wide: read(false), narrow: read(true) }
                            }
                            None => Block::Code { language, code: text, open },
                        };
                        emit(block, &mut blocks, &mut inline, &mut lists, &mut marked, &mut items);
                    }
                }
                TagEnd::Item => {
                    flush_item(&mut inline, &mut lists, &mut marked, &mut items);
                    marked.pop();
                }
                TagEnd::List(_) => {
                    lists.pop();
                    if lists.is_empty() && !items.is_empty() {
                        blocks.push(Block::List(std::mem::take(&mut items)));
                    }
                }
                TagEnd::TableCell => {
                    if let (Some(i), Some(t)) = (inline.take(), &mut table) {
                        t.cells.push(i.finish());
                    }
                }
                TagEnd::TableHead => {
                    if let Some(t) = &mut table {
                        t.header = std::mem::take(&mut t.cells);
                    }
                }
                TagEnd::TableRow => {
                    if let Some(t) = &mut table {
                        let row = std::mem::take(&mut t.cells);
                        t.rows.push(row);
                    }
                }
                TagEnd::Table => {
                    if let Some(t) = table.take() {
                        emit(Block::Table { header: t.header, rows: t.rows }, &mut blocks, &mut inline, &mut lists, &mut marked, &mut items);
                    }
                }
                TagEnd::Image if image.is_some() => {
                    if let Some((src, alt)) = image.take() {
                        emit(Block::Image { src, alt }, &mut blocks, &mut inline, &mut lists, &mut marked, &mut items);
                    }
                    // Text after it on the same line is a paragraph, or the item's next line.
                    inline = Some(Inline::default());
                }
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link | TagEnd::Image => target(&mut inline, &mut quote_text).end(),
                _ => {}
            },
            Event::Text(s) => {
                if let Some((_, c)) = &mut code {
                    c.push_str(&s);
                } else {
                    target(&mut inline, &mut quote_text).push_str(&s);
                }
            }
            Event::Code(s) => target(&mut inline, &mut quote_text).code(&s),
            // A dollar against a letter or digit is money or a variable: `$5-$10`, `$HOME/$USER`.
            Event::InlineMath(s) => {
                let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
                let t = target(&mut inline, &mut quote_text);
                if word(markdown[..range.start].chars().next_back()) || word(markdown[range.end..].chars().next()) {
                    t.push_str(&markdown[range]);
                } else {
                    t.math(&s, "$");
                }
            }
            // A display formula leaves its paragraph as a block, as an image does.
            Event::DisplayMath(s) if heading.is_none() && quote == 0 && table.is_none() => {
                if let Some(i) = inline.take() {
                    let t = i.finish();
                    if !t.text.trim().is_empty() {
                        if lists.is_empty() {
                            blocks.push(Block::Paragraph(t));
                        } else {
                            inline = Some(Inline { text: t, open: vec![] });
                            flush_item(&mut inline, &mut lists, &mut marked, &mut items);
                        }
                    }
                }
                emit(Block::Math { tex: s.trim().to_owned() }, &mut blocks, &mut inline, &mut lists, &mut marked, &mut items);
                inline = Some(Inline::default());
            }
            Event::DisplayMath(s) => target(&mut inline, &mut quote_text).math(&s, "$$"),
            Event::Html(s) | Event::InlineHtml(s) => target(&mut inline, &mut quote_text).push_str(&s),
            Event::SoftBreak => target(&mut inline, &mut quote_text).push_str(" "),
            Event::HardBreak => target(&mut inline, &mut quote_text).push_str("\n"),
            Event::Rule => emit(Block::Rule, &mut blocks, &mut inline, &mut lists, &mut marked, &mut items),
            Event::TaskListMarker(done) => target(&mut inline, &mut quote_text).push_str(if done { "☑ " } else { "☐ " }),
            _ => {}
        }
    }
    if let Some(i) = inline.take() {
        let t = i.finish();
        if !t.text.trim().is_empty() {
            blocks.push(Block::Paragraph(t));
        }
    }
    blocks
}

/// `markdown` read as inline runs only, as Foundation's `.inlineOnlyPreservingWhitespace` reads a
/// page's `Text{markdown = true}`: bold, italic, strikethrough, inline code and links take their
/// marks; a line that would open a heading, list, quote, fence or rule stays as written, and every
/// line break and leading space is kept.
pub fn inline(markdown: &str) -> Text {
    let mut out = Inline::default();
    for (n, line) in markdown.split('\n').enumerate() {
        if n > 0 {
            out.push_str("\n");
        }
        let body = line.trim_start();
        out.push_str(&line[..line.len() - body.len()]);
        if body.is_empty() {
            continue;
        }
        // A line by itself, its block marker escaped, so it can only be a paragraph.
        let escaped = escape_block_start(body);
        for event in Parser::new_ext(&escaped, Options::ENABLE_STRIKETHROUGH) {
            match event {
                Event::Start(Tag::Emphasis) => out.begin(Mark { italic: true, ..Mark::default() }),
                Event::Start(Tag::Strong) => out.begin(Mark { bold: true, ..Mark::default() }),
                Event::Start(Tag::Strikethrough) => out.begin(Mark { strike: true, ..Mark::default() }),
                Event::Start(Tag::Link { dest_url, .. }) | Event::Start(Tag::Image { dest_url, .. }) => out.begin(Mark { link: Some(dest_url.to_string()), ..Mark::default() }),
                Event::End(TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link | TagEnd::Image) => out.end(),
                Event::Text(s) | Event::Html(s) | Event::InlineHtml(s) => out.push_str(&s),
                Event::Code(s) => out.code(&s),
                Event::SoftBreak | Event::HardBreak => out.push_str("\n"),
                _ => {}
            }
        }
        while !out.open.is_empty() {
            out.end();
        }
    }
    out.finish()
}

/// `line` (no leading space) with the character that would open a block escaped: `#`, `>`, a
/// bullet, an ordered item's `.` or `)`, a fence, a rule, an HTML block's `<`, a link reference
/// definition's `[` and a table's `|`.
fn escape_block_start(line: &str) -> String {
    let first = line.chars().next().unwrap_or(' ');
    let rest = &line[first.len_utf8()..];
    let spaced = rest.is_empty() || rest.starts_with([' ', '\t']);
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if (1..=9).contains(&digits) && line[digits..].starts_with(['.', ')']) && (line[digits + 1..].is_empty() || line[digits + 1..].starts_with([' ', '\t'])) {
        return format!("{}\\{}", &line[..digits], &line[digits..]);
    }
    let rule = matches!(first, '-' | '*' | '_') && line.chars().filter(|c| *c == first).count() >= 3 && line.chars().all(|c| c == first || c == ' ' || c == '\t');
    let block = match first {
        '#' | '>' | '|' => true,
        // An autolink or inline HTML opens a paragraph; an HTML block or a definition (which draws nothing) does not.
        '<' | '[' => !matches!(Parser::new(line).next(), Some(Event::Start(Tag::Paragraph))),
        '-' | '+' | '*' => spaced || rule,
        '_' => rule,
        '`' | '~' => line.starts_with("```") || line.starts_with("~~~"),
        _ => false,
    };
    if block { format!("\\{line}") } else { line.to_owned() }
}

/// What a colour swatch sits on after its hex code: narrow no-break spaces, so it cannot wrap away
/// from the code.
const SWATCH_ROOM: &str = "\u{202F}\u{202F}\u{202F}\u{202F}\u{202F}\u{202F}\u{202F}\u{202F}\u{202F}\u{202F}\u{202F}\u{202F}";
/// What the arrow after a web link sits on, the ends of a chip on either side of its words, and the
/// ends of the box behind inline code.
const ARROW_ROOM: &str = "\u{202F}\u{202F}\u{202F}\u{202F}\u{202F}\u{202F}";
const CHIP_ROOM: &str = "\u{202F}\u{202F}\u{202F}\u{202F}";
const CODE_ROOM: &str = "\u{202F}\u{202F}";

/// A text with the room its drawn marks need.
#[derive(Clone, Debug, PartialEq)]
pub struct Roomed {
    pub text: String,
    pub runs: Vec<Run>,
    /// Each swatch's place and 0xRRGGBBAA.
    pub swatches: Vec<(usize, u32)>,
    /// Where each web link's arrow goes.
    pub arrows: Vec<usize>,
}

/// Whether `address` is a web page, whose link has an arrow.
pub fn is_page(address: &str) -> bool {
    address.starts_with("https://") || address.starts_with("http://")
}

/// `text` as it is drawn, with room beside each inline code span, after one that names a hex colour
/// and after each web link, and inside each chip's ends. Only the drawing reads this; `without_room` takes
/// the room back out of a copy.
pub fn with_room(text: &str, runs: &[Run]) -> Option<Roomed> {
    /// Where a room goes against the run it is for: in it at its start or end, or outside it.
    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum Side {
        Tail,
        After,
        Before,
        Head,
    }
    let flat = flatten(runs);
    let mut rooms: Vec<(usize, Side, &str, Option<u32>)> = vec![];
    for (n, r) in flat.iter().enumerate() {
        let (start, end) = (r.range.start, r.range.end);
        if r.mark.badge.is_some() {
            rooms.extend([(start, Side::Head, CHIP_ROOM, None), (end, Side::Tail, CHIP_ROOM, None)]);
            continue;
        }
        if r.mark.code {
            // Code styled inside is several runs in one box.
            if n == 0 || flat[n - 1].range.end != start || !flat[n - 1].mark.code {
                rooms.push((start, Side::Before, CODE_ROOM, None));
            }
            if let Some(hex) = wheel_chat::fences::hex_swatch(text[r.range.clone()].to_owned()) {
                rooms.push((end, Side::After, SWATCH_ROOM, Some(rgba_of(&hex))));
            } else if flat.get(n + 1).is_none_or(|next| next.range.start != end || !next.mark.code) {
                rooms.push((end, Side::After, CODE_ROOM, None));
            }
        }
        if let Some(link) = r.mark.link.as_ref().filter(|l| is_page(l)) {
            // A link styled inside is several runs; its arrow follows the last.
            if flat.get(n + 1).is_none_or(|next| next.range.start != end || next.mark.link.as_ref() != Some(link)) {
                rooms.push((end, Side::After, ARROW_ROOM, None));
            }
        }
    }
    if rooms.is_empty() {
        return None;
    }
    rooms.sort_by_key(|r| (r.0, r.1));
    let shift = |at: usize, inside: &dyn Fn(Side) -> bool| at + rooms.iter().filter(|r| r.0 < at || (r.0 == at && inside(r.1))).map(|r| r.2.len()).sum::<usize>();
    let mut out = String::with_capacity(text.len() + rooms.len() * SWATCH_ROOM.len());
    let (mut from, mut swatches, mut arrows) = (0, vec![], vec![]);
    for (at, side, room, swatch) in &rooms {
        out.push_str(&text[from..*at]);
        from = *at;
        match swatch {
            Some(rgba) => swatches.push((out.len(), *rgba)),
            None if *side == Side::After && *room == ARROW_ROOM => arrows.push(out.len()),
            None => {}
        }
        out.push_str(room);
    }
    out.push_str(&text[from..]);
    let runs = flat.iter().map(|r| Run { range: shift(r.range.start, &|s| s != Side::Head)..shift(r.range.end, &|s| s == Side::Tail), mark: r.mark.clone() }).collect();
    Some(Roomed { text: out, runs, swatches, arrows })
}

/// Copied text without the room `with_room` added, the part of it a selection caught included.
pub fn without_room(copied: &str) -> String {
    let copied = &without_formula_room(copied);
    let narrow = '\u{202F}';
    let mut out = String::with_capacity(copied.len());
    let mut chars = copied.chars().peekable();
    while let Some(c) = chars.next() {
        let mut run = 1;
        while c == narrow && chars.next_if_eq(&narrow).is_some() {
            run += 1;
        }
        // One on its own inside the text is the writer's (French punctuation).
        if c != narrow || (run == 1 && !out.is_empty() && chars.peek().is_some()) {
            out.push(c);
        }
    }
    out
}

/// Formulas' sources. In a drawn text each stands as two variation selectors, which take no width,
/// so a copy of the text can put the source back without carrying a second string beside it.
static SOURCES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
const SOURCE_BASE: u32 = 0xE0100;
const SOURCE_DIGITS: u32 = 240;

pub fn is_formula_mark(c: char) -> bool {
    (SOURCE_BASE..SOURCE_BASE + SOURCE_DIGITS).contains(&u32::from(c))
}

fn mark_of(source: &str) -> Option<String> {
    let mut sources = SOURCES.lock().unwrap_or_else(|e| e.into_inner());
    let n = sources.iter().position(|s| s == source).unwrap_or_else(|| {
        sources.push(source.to_owned());
        sources.len() - 1
    });
    let n = u32::try_from(n).ok()?;
    [n / SOURCE_DIGITS, n % SOURCE_DIGITS].into_iter().map(|d| (d < SOURCE_DIGITS).then(|| char::from_u32(SOURCE_BASE + d)).flatten()).collect()
}

/// `range` of a drawn text, widened so that a formula it touches is taken whole.
pub fn whole_formulas(text: &str, range: Range<usize>) -> Range<usize> {
    let (mut out, mut chars) = (range.clone(), text.char_indices().peekable());
    while let Some((start, c)) = chars.next() {
        if !is_formula_mark(c) {
            continue;
        }
        let mut end = start + c.len_utf8();
        while let Some((at, c)) = chars.next_if(|(_, c)| is_formula_mark(*c) || *c == '\u{202F}') {
            end = at + c.len_utf8();
        }
        if start < range.end && range.start < end {
            out = out.start.min(start)..out.end.max(end);
        }
    }
    out
}

/// `text` as drawn, each formula `width` says it can draw replaced by its mark and that many narrow
/// no-break spaces: the text, its runs moved to match (the formula's own keeps its `math`), and each
/// formula's (byte position, TeX).
pub fn formula_room(text: &str, runs: &[Run], mut width: impl FnMut(&str) -> Option<usize>) -> Option<(String, Vec<Run>, Vec<(usize, String)>)> {
    let formulas: Vec<(Range<usize>, String, usize, String)> = runs.iter().filter_map(|r| {
        let tex = r.mark.math.as_deref()?;
        Some((r.range.clone(), tex.to_owned(), width(tex)?, mark_of(&text[r.range.clone()])?))
    }).collect();
    if formulas.is_empty() {
        return None;
    }
    let (mut out, mut at, mut moved, mut placed) = (String::new(), 0, vec![], vec![]);
    for (range, tex, spaces, mark) in formulas {
        out.push_str(&text[at..range.start]);
        let start = out.len();
        out.push_str(&mark);
        out.extend(std::iter::repeat_n('\u{202F}', spaces));
        moved.push((range.clone(), start..out.len()));
        placed.push((start, tex));
        at = range.end;
    }
    out.push_str(&text[at..]);
    // Where a byte outside every formula, or a formula's edge, now sits.
    let shift = |p: usize| match moved.iter().rev().find(|(old, _)| old.start <= p) {
        None => p,
        Some((old, new)) if p == old.start => new.start,
        Some((old, new)) if p < old.end => new.end,
        Some((old, new)) => new.end + (p - old.end),
    };
    let runs = runs.iter().map(|r| Run { range: shift(r.range.start)..shift(r.range.end), mark: r.mark.clone() }).collect();
    Some((out, runs, placed))
}

/// Copied text with each formula's mark and room turned back into its source.
pub fn without_formula_room(copied: &str) -> String {
    let sources = SOURCES.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = String::with_capacity(copied.len());
    let mut chars = copied.chars().peekable();
    while let Some(c) = chars.next() {
        let digit = |c: char| u32::from(c) - SOURCE_BASE;
        let source = is_formula_mark(c).then(|| chars.next_if(|c| is_formula_mark(*c))).flatten().and_then(|low| sources.get((digit(c) * SOURCE_DIGITS + digit(low)) as usize));
        match source {
            Some(source) => {
                while chars.next_if_eq(&'\u{202F}').is_some() {}
                out.push_str(source);
            }
            None => out.push(c),
        }
    }
    out
}

/// 3, 6 or 8 hex digits as 0xRRGGBBAA.
fn rgba_of(digits: &str) -> u32 {
    let n = u32::from_str_radix(digits, 16).unwrap_or(0);
    match digits.len() {
        3 => ((n >> 8) * 17) << 24 | ((n >> 4 & 0xf) * 17) << 16 | ((n & 0xf) * 17) << 8 | 0xff,
        6 => n << 8 | 0xff,
        _ => n,
    }
}

/// A table while its cells arrive: `cells` is the row being filled.
#[derive(Default)]
struct TableBuild {
    header: Vec<Text>,
    rows: Vec<Vec<Text>>,
    cells: Vec<Text>,
}

/// The inline text being filled: the open item, cell or paragraph first, else the open quote,
/// else a paragraph started for text that arrives outside any.
fn target<'a>(inline: &'a mut Option<Inline>, quote: &'a mut Option<Inline>) -> &'a mut Inline {
    if inline.is_some() {
        return inline.as_mut().unwrap();
    }
    if quote.is_some() {
        return quote.as_mut().unwrap();
    }
    inline.get_or_insert_with(Inline::default)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(t: &Text) -> &str {
        &t.text
    }

    #[test]
    fn a_formula_beside_code_and_a_link_copies_back_as_written() {
        let Block::Paragraph(t) = &parse("`f`$x$ [the log](https://a.dev)$y$")[0] else { panic!() };
        let (text, runs, _) = formula_room(&t.text, &t.runs, |_| Some(2)).unwrap();
        let roomed = with_room(&text, &runs).unwrap();
        assert_eq!(roomed.arrows.len(), 1);
        assert_eq!(roomed.runs.iter().filter(|r| r.mark.math.is_some()).count(), 2);
        assert_eq!(without_room(&roomed.text), "f$x$ the log$y$");
    }

    #[test]
    fn a_formula_s_room_copies_back_as_its_source() {
        let Block::Paragraph(t) = &parse("a $x^2$ **b**")[0] else { panic!() };
        let (text, runs, placed) = formula_room(&t.text, &t.runs, |_| Some(3)).unwrap();
        assert_eq!(placed, [(2, "x^2".to_owned())]);
        assert_eq!(without_room(&text), "a $x^2$ b");
        let bold = runs.iter().find(|r| r.mark.bold).unwrap();
        assert_eq!(&text[bold.range.clone()], "b");
        // A selection starting inside the formula's room takes the formula whole.
        let inside = text.find('\u{202F}').unwrap() + 3;
        assert_eq!(without_room(&text[whole_formulas(&text, inside..text.len())]), "$x^2$ b");
    }

    #[test]
    fn formulas_split_from_money() {
        let blocks = parse("Euler: $e^{i\\pi}+1=0$ holds.\n\n$$\\sum_{i=1}^n i$$\n\nIt costs $5 and $10.");
        let Block::Paragraph(first) = &blocks[0] else { panic!("{blocks:?}") };
        assert_eq!(first.text, "Euler: $e^{i\\pi}+1=0$ holds.");
        assert_eq!(first.runs.iter().filter_map(|r| r.mark.math.as_deref()).collect::<Vec<_>>(), ["e^{i\\pi}+1=0"]);
        assert_eq!(blocks[1], Block::Math { tex: "\\sum_{i=1}^n i".into() });
        let Block::Paragraph(money) = &blocks[2] else { panic!("{blocks:?}") };
        assert_eq!((money.text.as_str(), money.runs.len()), ("It costs $5 and $10.", 0));
        assert_eq!(blocks.len(), 3);
        for money in ["It costs $5-$10.", "US$5 and US$10", "$20/$30", "set $HOME/$USER"] {
            let Block::Paragraph(t) = &parse(money)[0] else { panic!() };
            assert_eq!((t.text.as_str(), t.runs.len()), (money, 0));
        }
    }

    #[test]
    fn paragraphs_headings_and_inline_marks() {
        let blocks = parse("# Title\n\nSome **bold** and *it* and `code` and [a link](https://x.y).\n");
        assert_eq!(blocks.len(), 2);
        let Block::Heading { level, text } = &blocks[0] else { panic!("{blocks:?}") };
        assert_eq!((*level, plain(text)), (1, "Title"));
        let Block::Paragraph(p) = &blocks[1] else { panic!("{blocks:?}") };
        assert_eq!(p.text, "Some bold and it and code and a link.");
        let marks: Vec<(&str, &Mark)> = p.runs.iter().map(|r| (&p.text[r.range.clone()], &r.mark)).collect();
        assert_eq!(marks[0], ("bold", &Mark { bold: true, ..Mark::default() }));
        assert_eq!(marks[1], ("it", &Mark { italic: true, ..Mark::default() }));
        assert_eq!(marks[2], ("code", &Mark { code: true, ..Mark::default() }));
        assert_eq!(marks[3], ("a link", &Mark { link: Some("https://x.y".into()), ..Mark::default() }));
    }

    #[test]
    fn a_hex_colour_in_code_gets_room_for_its_swatch_and_copies_without_it() {
        let Block::Paragraph(p) = &parse("`#0af`, **b** and `#zz`")[0] else { panic!() };
        let Roomed { text, runs, swatches, .. } = with_room(&p.text, &p.runs).unwrap();
        assert_eq!(swatches, vec![(CODE_ROOM.len() + 4, 0x00aaffff)]);
        assert_eq!(text, format!("{CODE_ROOM}#0af{SWATCH_ROOM}, b and {CODE_ROOM}#zz{CODE_ROOM}"));
        let marked: Vec<&str> = runs.iter().map(|r| &text[r.range.clone()]).collect();
        assert_eq!(marked, vec!["#0af", "b", "#zz"]);
        assert_eq!(without_room(&text), p.text);
        assert_eq!(without_room("#0af\u{202F}"), "#0af");
        assert_eq!(without_room("Oui\u{202F}!"), "Oui\u{202F}!");
    }

    #[test]
    fn a_chip_and_a_web_link_get_room_that_no_copy_holds() {
        let read = parse("See [the **docs**](https://a.b), [here](wheel://pane/p1) [New](wheel://badge/green)");
        let Block::Paragraph(p) = &read[0] else { panic!() };
        assert_eq!(p.text, "See the docs, here New");
        let room = with_room(&p.text, &p.runs).unwrap();
        assert_eq!(room.text, format!("See the docs{ARROW_ROOM}, here {CHIP_ROOM}New{CHIP_ROOM}"));
        assert_eq!(room.arrows, vec!["See the docs".len()]);
        let chip = room.runs.iter().find(|r| r.mark.badge.is_some()).unwrap();
        assert_eq!(&room.text[chip.range.clone()], format!("{CHIP_ROOM}New{CHIP_ROOM}"));
        assert_eq!(without_room(&room.text), p.text);
    }

    #[test]
    fn layout_tags_hold_the_markdown_a_reply_does() {
        let read = parse(&wheel_chat::marks::reply_markdown("<card>\n  - one\n  - two\n  <row><icon name=\"check\"/> **Done** <badge>New</badge></row>\n</card>".into(), String::new()));
        let [Block::Tags { wide, .. }] = &read[..] else { panic!("{read:?}") };
        let [TagBlock::Box { nodes, .. }] = &wide[..] else { panic!("{wide:?}") };
        let [TagBlock::Text { blocks, .. }, TagBlock::Row { nodes: row, .. }] = &nodes[..] else { panic!("{nodes:?}") };
        assert!(matches!(&blocks[..], [Block::List(items)] if items.len() == 2));
        assert!(matches!(&row[..], [TagBlock::Icon { .. }, TagBlock::Box { .. }]), "{row:?}");
    }

    #[test]
    fn fenced_code_keeps_its_language_and_drops_the_fence_newline() {
        let blocks = parse("Before:\n\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\nAfter.");
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[1], Block::Code { language: Some("rust".into()), code: "fn main() {\n    println!(\"hi\");\n}".into(), open: false });
        assert_eq!(blocks[2], Block::Paragraph(Text { text: "After.".into(), runs: vec![] }));
    }

    #[test]
    fn lists_nest_and_number() {
        let blocks = parse("1. one\n2. two\n   - inner\n");
        let Block::List(items) = &blocks[0] else { panic!("{blocks:?}") };
        let seen: Vec<(usize, &str, &str)> = items.iter().map(|i| (i.depth, i.marker.as_str(), plain(&i.text))).collect();
        assert_eq!(seen, vec![(0, "1.", "one"), (0, "2.", "two"), (1, "•", "inner")]);
    }

    #[test]
    fn a_block_inside_an_item_stays_under_its_item_and_keeps_the_numbering() {
        let blocks = parse("1. Run:\n   ```sh\n   make\n   ```\n2. two\n   - inner\n\n   more text\n3. three\n");
        assert_eq!(blocks.len(), 1, "{blocks:?}");
        let Block::List(items) = &blocks[0] else { panic!("{blocks:?}") };
        let seen: Vec<(usize, &str, &str, bool)> = items.iter().map(|i| (i.depth, i.marker.as_str(), plain(&i.text), i.block.is_some())).collect();
        assert_eq!(seen, vec![(0, "1.", "Run:", false), (0, "", "", true), (0, "2.", "two", false), (1, "•", "inner", false), (0, "", "more text", false), (0, "3.", "three", false)]);
        assert_eq!(items[1].block.as_deref(), Some(&Block::Code { language: Some("sh".into()), code: "make".into(), open: false }));
    }

    #[test]
    fn tables_and_quotes() {
        let blocks = parse("| a | b |\n| - | - |\n| 1 | **2** |\n\n> quoted\n> words\n");
        let Block::Table { header, rows } = &blocks[0] else { panic!("{blocks:?}") };
        assert_eq!(header.iter().map(plain).collect::<Vec<_>>(), vec!["a", "b"]);
        assert_eq!(rows[0].iter().map(plain).collect::<Vec<_>>(), vec!["1", "2"]);
        assert!(rows[0][1].runs[0].mark.bold);
        assert_eq!(blocks[1], Block::Quote(Text { text: "quoted words".into(), runs: vec![] }));
    }

    #[test]
    fn a_fence_still_streaming_is_open() {
        let closed = parse("```mermaid\nflowchart LR\n  A --> B\n```\n");
        assert_eq!(closed, vec![Block::Code { language: Some("mermaid".into()), code: "flowchart LR\n  A --> B".into(), open: false }]);
        let open = parse("Here:\n\n```mermaid\nflowchart LR\n  A --> ");
        assert_eq!(open[1], Block::Code { language: Some("mermaid".into()), code: "flowchart LR\n  A --> ".into(), open: true });
        assert!(matches!(parse("```\n```")[0], Block::Code { open: false, .. }));
        assert!(matches!(parse("    indented")[0], Block::Code { open: false, .. }));
    }

    #[test]
    fn an_image_splits_its_paragraph_and_stays_a_link_in_a_table() {
        let blocks = parse("Before ![a *chart*](out/chart.png) after.\n\n![](/tmp/x.png)\n![two\nlines](y.png)\n\n- ![dot *b*](d.png) ![e](e.png)\n\n| ![t](t.png) |\n| - |\n| x |\n");
        assert_eq!(blocks[0], Block::Paragraph(Text { text: "Before ".into(), runs: vec![] }));
        assert_eq!(blocks[1], Block::Image { src: "out/chart.png".into(), alt: "a chart".into() });
        assert_eq!(blocks[2], Block::Paragraph(Text { text: " after.".into(), runs: vec![] }));
        assert_eq!(blocks[3], Block::Image { src: "/tmp/x.png".into(), alt: String::new() });
        assert_eq!(blocks[4], Block::Image { src: "y.png".into(), alt: "two lines".into() });
        let Block::List(items) = &blocks[5] else { panic!("{blocks:?}") };
        assert_eq!(items.len(), 2, "{items:?}");
        assert_eq!((items[0].marker.as_str(), items[0].block.as_deref()), ("•", Some(&Block::Image { src: "d.png".into(), alt: "dot b".into() })));
        assert_eq!((items[1].marker.as_str(), items[1].block.as_deref()), ("", Some(&Block::Image { src: "e.png".into(), alt: "e".into() })));
        let Block::Table { header, .. } = &blocks[6] else { panic!("{blocks:?}") };
        assert_eq!(header[0].runs[0].mark.link.as_deref(), Some("t.png"));
        assert_eq!(blocks.len(), 7);
    }

    #[test]
    fn flatten_splits_nested_marks_into_disjoint_runs() {
        let runs = vec![
            Run { range: 0..10, mark: Mark { bold: true, ..Mark::default() } },
            Run { range: 3..6, mark: Mark { italic: true, ..Mark::default() } },
        ];
        let flat = flatten(&runs);
        assert_eq!(flat.iter().map(|r| (r.range.clone(), r.mark.bold, r.mark.italic)).collect::<Vec<_>>(), vec![(0..3, true, false), (3..6, true, true), (6..10, true, false)]);
    }

    #[test]
    fn highlight_colours_a_known_language_and_skips_an_unknown_one() {
        let runs = highlight(Some("rust"), "fn main() {}\nlet x = 1;").unwrap();
        assert!(runs.len() > 2, "{runs:?}");
        assert!(runs.iter().all(|r| r.mark.color.is_some()));
        assert!(runs.windows(2).all(|w| w[0].range.end <= w[1].range.start), "overlap: {runs:?}");
        let colours: std::collections::HashSet<u32> = runs.iter().filter_map(|r| r.mark.color).collect();
        assert!(colours.len() > 1, "one colour only: {colours:?}");
        assert!(highlight(Some("no-such-language"), "x").is_none());
        assert!(highlight(None, "x").is_none());
    }

    #[test]
    fn inline_marks_runs_and_keeps_block_syntax_and_whitespace_as_written() {
        let t = inline("**bold** and *it* `code` ~~gone~~ [link](https://example.com)");
        assert_eq!(t.text, "bold and it code gone link");
        let mark = |s: &str| t.runs.iter().find(|r| &t.text[r.range.clone()] == s).map(|r| r.mark.clone()).unwrap();
        assert!(mark("bold").bold);
        assert!(mark("it").italic);
        assert!(mark("code").code);
        assert!(mark("gone").strike);
        assert_eq!(mark("link").link.as_deref(), Some("https://example.com"));
        // Block markers, task boxes, line breaks and leading spaces stay as written.
        for raw in ["# not a heading", "- not a list", "1. not a list", "> not a quote", "---", "[x] done item", "[WIP]: draft", "<div>", "```", "a\n  b"] {
            assert_eq!(inline(raw).text, raw);
        }
        // An autolink opening a line is a link, as it is mid-line.
        assert!(inline("<https://example.com> docs").runs.iter().any(|r| r.mark.link.as_deref() == Some("https://example.com")));
        assert!(inline("- **b**").runs.iter().any(|r| r.mark.bold));
    }
}
