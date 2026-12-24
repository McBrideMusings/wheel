//! The layout tags a reply may hold beside its Markdown: `card`, `box`, `row`, `grid`, `grid-item`,
//! `divider`, `icon`, `title`, `text`, `caption` and `badge`. They are read as data, never run: an
//! unknown tag gives its inner text, a value a tag does not know gives the default, and a tag never
//! closed closes where its parent does, or at the end of the reply while it still streams.
//! `marks` finds a block of them and hands it over as a `wheel-tags` fence; `reply_tags` reads that.

/// The fence language of a block of layout tags.
pub const TAGS_FENCE: &str = "wheel-tags";
/// What a badge inside a sentence or a table cell links to, followed by its colour's name.
pub const BADGE: &str = "wheel://badge/";

const CONTAINERS: [&str; 9] = ["card", "box", "row", "grid", "grid-item", "title", "text", "caption", "badge"];
const VOIDS: [&str; 2] = ["icon", "divider"];

/// The colours a tag may name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum TagColor {
    /// The card's own quiet ground.
    Surface,
    Slate,
    Green,
    Blue,
    Purple,
    Amber,
    Red,
}

impl TagColor {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "surface" | "plain" => Self::Surface,
            "slate" | "gray" | "grey" | "neutral" => Self::Slate,
            "green" | "success" => Self::Green,
            "blue" | "info" | "accent" => Self::Blue,
            "purple" | "violet" => Self::Purple,
            "amber" | "yellow" | "orange" | "warning" => Self::Amber,
            "red" | "danger" | "error" => Self::Red,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Surface => "surface",
            Self::Slate => "slate",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Amber => "amber",
            Self::Red => "red",
        }
    }
}

#[uniffi::export]
pub fn tag_color_name(color: TagColor) -> String {
    color.name().to_owned()
}

#[uniffi::export]
pub fn tag_color(name: String) -> Option<TagColor> {
    TagColor::named(&name)
}

#[uniffi::export]
pub fn reply_tags_fence() -> String {
    TAGS_FENCE.to_owned()
}

/// What a colour is drawn on, 0xRRGGBB: Radix steps, as in the Slate tokens (DESIGN.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct TagShades {
    /// An icon tile's fill, and the icon on it.
    pub tile: u32,
    pub on_tile: u32,
    /// A box's or a badge's fill, and the coloured text on it.
    pub wash: u32,
    pub text: u32,
}

#[uniffi::export]
pub fn tag_shades(color: TagColor, dark: bool) -> TagShades {
    let (tile, on_tile, wash, text) = match (color, dark) {
        (TagColor::Surface, true) => (0x2e3135, 0xedeef0, 0x212225, 0xedeef0),
        (TagColor::Surface, false) => (0xe0e1e6, 0x1c2024, 0xf0f0f3, 0x1c2024),
        (TagColor::Slate, true) => (0x5a6169, 0xffffff, 0x363a3f, 0xedeef0),
        (TagColor::Slate, false) => (0x60646c, 0xffffff, 0xe0e1e6, 0x1c2024),
        (TagColor::Green, true) => (0x218358, 0xffffff, 0x132d21, 0x3dd68c),
        (TagColor::Green, false) => (0x218358, 0xffffff, 0xe6f6eb, 0x1e764f),
        (TagColor::Blue, true) => (0x0d74ce, 0xffffff, 0x0d2847, 0x70b8ff),
        (TagColor::Blue, false) => (0x0d74ce, 0xffffff, 0xe6f4fe, 0x0c68b9),
        (TagColor::Purple, true) => (0x6e56cf, 0xffffff, 0x291f43, 0xbaa7ff),
        (TagColor::Purple, false) => (0x6e56cf, 0xffffff, 0xf4f0fe, 0x6550b9),
        (TagColor::Amber, true) => (0xab6400, 0xffffff, 0x302008, 0xffca16),
        (TagColor::Amber, false) => (0xab6400, 0xffffff, 0xfff7c2, 0x9a5a00),
        (TagColor::Red, true) => (0xce2c31, 0xffffff, 0x3b1219, 0xff9592),
        (TagColor::Red, false) => (0xce2c31, 0xffffff, 0xfeebec, 0xce2c31),
    };
    TagShades { tile, on_tile, wash, text }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum TagAlign {
    Start,
    Center,
    End,
    /// The space between a row's parts; `Start` everywhere else.
    Between,
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct BoxStyle {
    pub fill: Option<TagColor>,
    pub border: bool,
    pub radius: f64,
    pub pad_x: f64,
    pub pad_y: f64,
    /// Points between its parts.
    pub gap: f64,
    /// Where its text and parts sit across it.
    pub align: TagAlign,
    /// Takes the width its row has left.
    pub grow: bool,
    /// The side of a square tile, whose fill is the colour's solid shade.
    pub side: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum TextRole {
    Body,
    Title,
    Caption,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct TagText {
    pub role: TextRole,
    /// The colour of all of it, and of its bold alone (a bold title in a coloured box).
    pub color: Option<TagColor>,
    pub bold_color: Option<TagColor>,
    pub strong: bool,
    pub align: Option<TagAlign>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum TagNode {
    Box { style: BoxStyle, nodes: Vec<TagNode> },
    /// `align` is across the row (its height), `justify` along it.
    Row { gap: f64, align: TagAlign, justify: TagAlign, nodes: Vec<TagNode> },
    Grid { columns: u32, gap: f64, nodes: Vec<TagNode> },
    Divider,
    /// A Lucide icon `size` points square.
    Icon { name: String, color: Option<TagColor>, size: f64 },
    Badge { label: String, color: TagColor },
    /// Markdown, drawn as a reply's is.
    Text { markdown: String, style: TagText },
}

/// A tag as written.
#[derive(Clone, Debug, PartialEq)]
struct Tag {
    name: String,
    attrs: Vec<(String, String)>,
    close: bool,
    void: bool,
    len: usize,
}

impl Tag {
    fn known(&self) -> bool {
        CONTAINERS.contains(&self.name.as_str()) || VOIDS.contains(&self.name.as_str())
    }
    fn get(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
    /// A bare attribute or `={true}`.
    fn flag(&self, key: &str) -> bool {
        self.get(key).is_some_and(|v| v != "false" && v != "none")
    }
    fn color(&self, key: &str) -> Option<TagColor> {
        self.get(key).and_then(TagColor::named)
    }
    /// A number of 4-point steps, or `8px`.
    fn space(&self, key: &str) -> Option<f64> {
        let v = self.get(key)?;
        let points = match v.strip_suffix("px") {
            Some(px) => px.trim().parse::<f64>().ok()?,
            None => match v {
                "none" => 0.,
                "xs" => 4.,
                "sm" => 8.,
                "md" => 12.,
                "lg" => 16.,
                "xl" => 20.,
                n => n.parse::<f64>().ok()? * 4.,
            },
        };
        points.is_finite().then(|| points.clamp(0., 48.))
    }
    fn align(&self, key: &str) -> Option<TagAlign> {
        Some(match self.get(key)? {
            "start" | "left" | "top" => TagAlign::Start,
            "center" | "middle" => TagAlign::Center,
            "end" | "right" | "bottom" => TagAlign::End,
            "between" | "space-between" => TagAlign::Between,
            _ => return None,
        })
    }
}

fn is_name(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'
}

/// The tag `s` starts with; None when it is not one, or not all here yet.
fn tag_at(s: &str) -> Option<Tag> {
    let mut at = s.strip_prefix('<').map(|_| 1)?;
    let close = s[at..].starts_with('/');
    at += usize::from(close);
    if !s[at..].starts_with(|c: char| c.is_ascii_lowercase()) {
        return None;
    }
    let end = at + s[at..].find(|c| !is_name(c))?;
    let name = s[at..end].to_owned();
    at = end;
    let mut attrs = vec![];
    loop {
        let space = s[at..].len() - s[at..].trim_start().len();
        at += space;
        let rest = &s[at..];
        if rest.starts_with('>') {
            let void = VOIDS.contains(&name.as_str());
            return Some(Tag { name, attrs, close, void, len: at + 1 });
        }
        if rest.starts_with("/>") {
            return Some(Tag { name, attrs, close, void: true, len: at + 2 });
        }
        let n = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))?;
        if n == 0 || space == 0 {
            return None;
        }
        let key = rest[..n].to_owned();
        at += n;
        let Some(value) = s[at..].strip_prefix('=') else {
            attrs.push((key, String::new()));
            continue;
        };
        at += 1;
        let (value, len) = match value.chars().next()? {
            q @ ('"' | '\'') => {
                let v = &value[1..][..value[1..].find(q)?];
                (v, v.len() + 2)
            }
            '{' => {
                let v = &value[1..][..value[1..].find('}')?];
                (v.trim().trim_matches(['"', '\'']), v.len() + 2)
            }
            _ => {
                let v = &value[..value.find(|c: char| c.is_whitespace() || c == '>')?];
                (v, v.len())
            }
        };
        attrs.push((key, value.trim().to_owned()));
        at += len;
    }
}

/// Whether a code span cannot reach over `between`, what stands between two of its backticks: it
/// holds a blank line, or a line that starts with a layout tag.
fn ends_text(between: &str) -> bool {
    let mut lines = between.split('\n').skip(1).peekable();
    while let Some(line) = lines.next() {
        let line = line.trim_start();
        if (line.is_empty() && lines.peek().is_some()) || tag_at(line).is_some_and(|t| t.known()) {
            return true;
        }
    }
    false
}

/// Bytes of code `s` starts with, none when it starts with none: a fence to its close, when `line`
/// says `s` is the start of a line's text, or a code span.
fn code_at(s: &str, line: bool) -> Option<usize> {
    let c = s.chars().next().filter(|c| *c == '`' || (line && *c == '~'))?;
    let run = s.len() - s.trim_start_matches(c).len();
    if line && run >= 3 {
        let mut at = s.find('\n').map_or(s.len(), |n| n + 1);
        while at < s.len() {
            let end = s[at..].find('\n').map_or(s.len(), |n| at + n + 1);
            let text = s[at..end].trim();
            at = end;
            if text.len() >= run && text.chars().all(|x| x == c) {
                break;
            }
        }
        return Some(at);
    }
    if c != '`' {
        return None;
    }
    let mut at = run;
    while let Some(n) = s[at..].find('`') {
        if ends_text(&s[at..at + n]) {
            break;
        }
        at += n;
        let here = s[at..].len() - s[at..].trim_start_matches('`').len();
        at += here;
        if here == run {
            return Some(at);
        }
    }
    // Backticks that never close are text.
    Some(run)
}

/// What a scan of a reply meets, outside code.
enum Piece<'a> {
    Text(&'a str),
    Tag(Tag),
}

/// `s` as text and tags, read only as far as the caller goes; code is always text.
fn pieces(s: &str) -> impl Iterator<Item = (usize, Piece<'_>)> {
    let (mut at, mut from) = (0, 0);
    let mut met: Option<(usize, Tag)> = None;
    std::iter::from_fn(move || {
        if let Some((at, tag)) = met.take() {
            return Some((at, Piece::Tag(tag)));
        }
        while let Some(c) = s[at..].chars().next() {
            // Only a backtick or a tilde asks where its line starts, which is a search back through it.
            let line = matches!(c, '`' | '~') && s[..at].rsplit('\n').next().is_none_or(|l| l.trim().is_empty());
            if let Some(n) = code_at(&s[at..], line) {
                at += n;
                continue;
            }
            if c == '\\' {
                at += 1 + s[at + 1..].chars().next().map_or(0, char::len_utf8);
                continue;
            }
            if let Some(tag) = tag_at(&s[at..]) {
                let (text, start) = (from, at);
                at += tag.len;
                from = at;
                if text < start {
                    met = Some((start, tag));
                    return Some((text, Piece::Text(&s[text..start])));
                }
                return Some((start, Piece::Tag(tag)));
            }
            at += c.len_utf8();
        }
        let text = std::mem::replace(&mut from, s.len());
        (text < s.len()).then(|| (text, Piece::Text(&s[text..])))
    })
}

/// Whether `line` opens a block of layout tags. A badge sits in a sentence, so it opens none.
pub(crate) fn opens(line: &str) -> bool {
    let t = line.trim_start_matches(' ');
    line.len() - t.len() <= 3 && tag_at(t).is_some_and(|tag| tag.known() && !tag.close && tag.name != "badge")
}

/// Bytes of `s`, which `opens`, that its block takes: to the tag that closes the first one, or all
/// of `s` when none does. A heading at the start of a line ends a block nobody closed.
pub(crate) fn span(s: &str) -> usize {
    let mut open: Vec<String> = vec![];
    let mut heading = None;
    for (at, piece) in pieces(s) {
        match piece {
            Piece::Text(text) => {
                let mut i = at;
                while heading.is_none() && i < at + text.len() {
                    let level = s[i..].len() - s[i..].trim_start_matches('#').len();
                    if s[..i].ends_with('\n') && (1..=6).contains(&level) && s[i + level..].starts_with(' ') {
                        heading = Some(i);
                    }
                    i += step(s, i);
                }
            }
            Piece::Tag(tag) if !tag.known() => {}
            Piece::Tag(tag) => {
                let end = at + tag.len;
                if tag.close {
                    if let Some(n) = open.iter().rposition(|o| *o == tag.name) {
                        open.truncate(n);
                    }
                } else if !tag.void {
                    open.push(tag.name);
                }
                if open.is_empty() {
                    // An icon alone takes the words after it on its line.
                    return if tag.void { end + s[end..].find('\n').unwrap_or(s.len() - end) } else { end };
                }
            }
        }
    }
    heading.unwrap_or(s.len())
}

/// `s`, a block of tags, with `change` made to the Markdown between them, each stretch on lines of
/// its own and without the indentation its tags gave it.
pub(crate) fn map_text(s: &str, change: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(s.len());
    let mut text = String::new();
    let put = |text: &mut String, out: &mut String| {
        let raw = std::mem::take(text);
        let words = raw.trim_start();
        // Words on their tag's own line stay on it: an icon reads them as beside it.
        let lead = &raw[..raw.len() - words.len()];
        if words.is_empty() {
            out.push_str(&raw);
        } else {
            out.push_str(if lead.contains('\n') { "\n" } else { "" });
            out.push_str(&change(&dedent(&raw)));
            out.push('\n');
        }
    };
    for (at, piece) in pieces(s) {
        match piece {
            Piece::Tag(tag) if tag.known() && tag.name != "badge" => {
                put(&mut text, &mut out);
                out.push_str(&s[at..at + tag.len]);
            }
            Piece::Tag(tag) => text.push_str(&s[at..at + tag.len]),
            Piece::Text(t) => text.push_str(t),
        }
    }
    put(&mut text, &mut out);
    out
}

/// A reply's Markdown with the layout tags it draws taken out, for a preview or a line of text. A tag
/// named in a sentence, outside any block, is the writer's word and stays; a badge draws anywhere.
#[uniffi::export]
pub fn without_tags(markdown: String) -> String {
    if !markdown.contains('<') {
        return markdown;
    }
    let markdown = whole(&markdown);
    let mut out = String::with_capacity(markdown.len());
    // Words apart by a tag are apart on screen, so a blank line stands between them.
    let mut parted = true;
    // Where the last block ends; another may open right there.
    let mut until = 0;
    for (at, piece) in pieces(markdown) {
        match piece {
            Piece::Tag(tag) if tag.name == "badge" => {}
            Piece::Tag(tag) if tag.known() && (at < until || starts_block(markdown, at, until)) => {
                if at >= until {
                    until = at + span(&markdown[at..]);
                }
                parted = true;
            }
            Piece::Text(t) if parted && t.trim().is_empty() => {}
            Piece::Text(t) if parted => {
                part(&mut out);
                out.push_str(&dedent(t));
                out.push_str(&t[t.trim_end().len()..]);
                parted = false;
            }
            Piece::Text(t) => out.push_str(t),
            Piece::Tag(tag) => {
                if parted {
                    part(&mut out);
                }
                out.push_str(&markdown[at..at + tag.len]);
                parted = false;
            }
        }
    }
    out
}

/// Whether the tag at byte `at` opens a block: first on its line, past any quote marks, or after
/// nothing but spaces since the block ending at `until`.
fn starts_block(s: &str, at: usize, until: usize) -> bool {
    let line = s[..at].rfind('\n').map_or(0, |n| n + 1);
    let before = &s[line.max(until)..at];
    before.trim_start_matches([' ', '>']).is_empty() && opens(&s[at..])
}

fn part(out: &mut String) {
    let words = out.trim_end().len();
    if words > 0 {
        out.truncate(words);
        out.push_str("\n\n");
    }
}

/// `markdown`, as `reply_markdown` gives it, with each block of layout tags as the words it draws,
/// in the order they are drawn: what a selection counts in.
#[uniffi::export]
pub fn unfold_tags(markdown: String) -> String {
    let mut out: Vec<String> = vec![];
    let mut lines = markdown.split('\n');
    while let Some(line) = lines.next() {
        let Some(ticks) = line.strip_suffix(TAGS_FENCE).filter(|t| t.len() > 3 && t.bytes().all(|b| b == b'`')) else {
            out.push(line.to_owned());
            continue;
        };
        let source: Vec<&str> = lines.by_ref().take_while(|l| *l != ticks).collect();
        let mut words = vec![];
        drawn_words(&reply_tags(source.join("\n"), false), &mut words);
        out.push(format!("\n{}\n", words.join("\n\n")));
    }
    out.join("\n")
}

fn drawn_words(nodes: &[TagNode], out: &mut Vec<String>) {
    for node in nodes {
        match node {
            TagNode::Text { markdown, .. } => out.push(markdown.clone()),
            TagNode::Badge { label, .. } => out.push(label.clone()),
            TagNode::Box { nodes, .. } | TagNode::Row { nodes, .. } | TagNode::Grid { nodes, .. } => drawn_words(nodes, out),
            TagNode::Divider | TagNode::Icon { .. } => {}
        }
    }
}

/// Whether `s`, which follows a tag's name, is the start of its attributes with more to come.
fn typing(mut s: &str) -> bool {
    loop {
        let t = s.trim_start();
        if t.is_empty() || t == "/" {
            return true;
        }
        if t.len() == s.len() {
            return false;
        }
        match t.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')) {
            None => return true,
            Some(0) => return false,
            Some(n) => s = &t[n..],
        }
        let Some(value) = s.strip_prefix('=') else { continue };
        let close = match value.chars().next() {
            None => return true,
            Some('{') => '}',
            Some(q @ ('"' | '\'')) => q,
            Some(_) => {
                let Some(n) = value.find(char::is_whitespace) else { return true };
                s = &value[n..];
                continue;
            }
        };
        let Some(n) = value[1..].find(close) else { return true };
        s = &value[n + 2..];
    }
}

/// `s` without a tag still being typed at its end, so a streaming reply never shows half of one.
pub(crate) fn whole(s: &str) -> &str {
    let Some(at) = s.rfind('<') else { return s };
    let tail = &s[at + 1..];
    let name = tail.strip_prefix('/').unwrap_or(tail);
    let typed = &name[..name.find(|c| !is_name(c)).unwrap_or(name.len())];
    let names = || CONTAINERS.iter().chain(&VOIDS);
    let starts_line = s[..at].rsplit('\n').next().is_none_or(|l| l.trim().is_empty());
    // Inside a tag nobody has closed yet, a `<` after words is the next tag.
    let inside = || {
        pieces(&s[..at]).fold(0i32, |open, (_, p)| match p {
            Piece::Tag(t) if t.known() && !t.void => (open + if t.close { -1 } else { 1 }).max(0),
            _ => open,
        }) > 0
    };
    let started = if typed.len() == name.len() { names().any(|n| n.starts_with(typed)) } else { names().any(|n| *n == typed) && typing(&name[typed.len()..]) };
    // Only a badge opens inside a sentence; `i <row` there is what the writer typed.
    let half = started && !tail.contains(['>', '\n']) && (typed == "badge" || starts_line || inside());
    // Read as the scan reads it, so a `<` inside code stays.
    let loose = || matches!(pieces(s).last(), Some((from, Piece::Text(_))) if !in_code(s, from, at));
    if half && tag_at(&s[at..]).is_none() && loose() { &s[..at] } else { s }
}

/// Bytes from `at` to the next place a scan of `s` looks: past a stretch of code, an escaped
/// character or one character.
fn step(s: &str, at: usize) -> usize {
    let line = s[at..].starts_with(['`', '~']) && s[..at].rsplit('\n').next().is_none_or(|l| l.trim().is_empty());
    code_at(&s[at..], line).unwrap_or_else(|| {
        let mut chars = s[at..].chars();
        match chars.next() {
            Some('\\') => 1 + chars.next().map_or(0, char::len_utf8),
            c => c.map_or(1, char::len_utf8),
        }
    })
}

/// Whether byte `at` of `s` is inside code, read from `from`, which is not.
fn in_code(s: &str, from: usize, at: usize) -> bool {
    let mut i = from;
    while i < at {
        i += step(s, i);
    }
    i > at
}

/// Each `<badge>` in `s` as the link both apps draw a chip for; other text as it was.
pub(crate) fn badges(s: &str) -> String {
    if !s.contains("<badge") {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut badge: Option<(TagColor, String)> = None;
    for (at, piece) in pieces(s) {
        match (piece, &mut badge) {
            (Piece::Tag(t), None) if t.name == "badge" && !t.close && !t.void => badge = Some((t.color("color").unwrap_or(TagColor::Slate), String::new())),
            (Piece::Tag(t), Some((color, label))) if t.name == "badge" && t.close => {
                out.push_str(&badge_link(label, *color));
                badge = None;
            }
            (Piece::Tag(t), None) => out.push_str(&s[at..at + t.len]),
            (Piece::Tag(_), Some(_)) => {}
            (Piece::Text(t), None) => out.push_str(t),
            (Piece::Text(t), Some((_, label))) => label.push_str(t),
        }
    }
    if let Some((color, label)) = badge {
        out.push_str(&badge_link(&label, color));
    }
    out
}

/// A badge's words with the Markdown in them taken out.
fn label_of(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ").replace(['[', ']', '`', '*', '\\', '|'], "")
}

fn badge_link(label: &str, color: TagColor) -> String {
    let label = label_of(label);
    if label.is_empty() { String::new() } else { format!("[{label}]({BADGE}{})", color.name()) }
}

/// The colour of the badge `url` stands for: none when it is not one.
#[uniffi::export]
pub fn badge_color(url: String) -> Option<TagColor> {
    url.strip_prefix(BADGE).and_then(TagColor::named)
}

/// `text` without the indentation all its lines share, blank ends trimmed. The first line's own
/// says nothing: it follows a tag.
fn dedent(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let indent = |l: &&str| l.len() - l.trim_start().len();
    let shared = lines.iter().skip(1).filter(|l| !l.trim().is_empty()).map(indent).min().unwrap_or(0);
    let out: Vec<&str> = lines.iter().enumerate().map(|(n, l)| if n == 0 { l.trim_start() } else { l.get(shared.min(indent(l))..).unwrap_or("") }).collect();
    out.join("\n").trim_matches('\n').trim_end().to_owned()
}

/// A tag open while its children arrive.
struct Open {
    tag: Tag,
    nodes: Vec<TagNode>,
    /// The Markdown since the last node.
    text: String,
    /// Where in `nodes` an icon is with words after it on its own line.
    beside: Vec<usize>,
}

impl Open {
    fn new(tag: Tag) -> Self {
        Open { tag, nodes: vec![], text: String::new(), beside: vec![] }
    }
    fn row(&self) -> bool {
        self.tag.name == "row"
    }
    /// The text so far as nodes: chips alone are chips, anything else is Markdown.
    fn flush(&mut self) {
        let raw = std::mem::take(&mut self.text);
        if raw.trim().is_empty() {
            return;
        }
        let icon = matches!(self.nodes.last(), Some(TagNode::Icon { .. })) && !raw[..raw.len() - raw.trim_start().len()].contains('\n');
        let mut chips = vec![];
        let mut inside: Option<TagColor> = None;
        let only = pieces(&raw).all(|(_, p)| match p {
            Piece::Tag(t) if t.name == "badge" => {
                inside = (!t.close).then(|| t.color("color").unwrap_or(TagColor::Slate));
                true
            }
            Piece::Text(t) => match inside {
                Some(color) => {
                    chips.push(TagNode::Badge { label: label_of(t), color });
                    true
                }
                None => t.trim().is_empty(),
            },
            Piece::Tag(_) => false,
        });
        if only {
            if self.row() || chips.len() == 1 {
                self.nodes.append(&mut chips);
            } else {
                self.nodes.push(TagNode::Row { gap: 6., align: TagAlign::Center, justify: self.tag.align("align").unwrap_or(TagAlign::Start), nodes: chips });
            }
            return;
        }
        if icon && !self.row() {
            self.beside.push(self.nodes.len() - 1);
        }
        self.nodes.push(TagNode::Text { markdown: badges(&dedent(&raw)), style: plain() });
    }
    fn close(mut self) -> Option<TagNode> {
        self.flush();
        let t = &self.tag;
        let mut nodes = std::mem::take(&mut self.nodes);
        for at in self.beside.iter().rev() {
            let text = nodes.remove(at + 1);
            let icon = std::mem::replace(&mut nodes[*at], TagNode::Divider);
            nodes[*at] = TagNode::Row { gap: 8., align: TagAlign::Center, justify: TagAlign::Start, nodes: vec![icon, grown(text)] };
        }
        Some(match t.name.as_str() {
            "row" => {
                let justify = t.align("justify").unwrap_or(TagAlign::Start);
                if justify == TagAlign::Start {
                    nodes = nodes.into_iter().map(grown).collect();
                } else if justify == TagAlign::Between {
                    // The first part takes the slack, so its words wrap and the last sits at the end.
                    nodes = nodes.into_iter().enumerate().map(|(n, x)| if n == 0 { grown(x) } else { x }).collect();
                }
                TagNode::Row { gap: t.space("gap").unwrap_or(12.), align: t.align("align").unwrap_or(TagAlign::Center), justify, nodes }
            }
            "grid" => {
                // Direct children that are not cells are cells of their own.
                let columns = t.get("columns").and_then(|c| c.parse::<u32>().ok()).unwrap_or(2).clamp(1, 4);
                TagNode::Grid { columns, gap: t.space("gap").unwrap_or(8.), nodes }
            }
            "title" | "text" | "caption" => {
                let role = match t.name.as_str() {
                    "title" => TextRole::Title,
                    "caption" => TextRole::Caption,
                    _ => TextRole::Body,
                };
                // `secondary` is the quiet text colour, which a caption already is.
                let quiet = matches!(t.get("color"), Some("secondary" | "muted" | "tertiary"));
                let strong = matches!(t.get("weight"), Some("medium" | "semibold" | "bold")) || role == TextRole::Title;
                let style = TagText { role: if quiet && role == TextRole::Body { TextRole::Caption } else { role }, color: t.color("color"), bold_color: None, strong, align: t.align("textAlign").or_else(|| t.align("align")) };
                if has_icon(&nodes) {
                    dress(&mut nodes, style);
                    let style = BoxStyle { fill: None, border: false, radius: 0., pad_x: 0., pad_y: 0., gap: 2., align: style.align.unwrap_or(TagAlign::Start), grow: false, side: None };
                    return Some(TagNode::Box { style, nodes });
                }
                let markdown = nodes.into_iter().filter_map(words).collect::<Vec<_>>().join("\n");
                if markdown.is_empty() {
                    return None;
                }
                TagNode::Text { markdown, style }
            }
            _ => {
                let style = box_style(t);
                if style.side.is_some() {
                    // A tile's icon takes the colour that reads on its fill.
                    for n in &mut nodes {
                        if let TagNode::Icon { color, size, .. } = n {
                            *color = None;
                            *size = size.min(style.side.unwrap_or(*size) * 0.6);
                        }
                    }
                } else if let Some(fill) = style.fill.filter(|f| *f != TagColor::Surface) {
                    tint(&mut nodes, fill);
                }
                TagNode::Box { style, nodes }
            }
        })
    }
}

fn plain() -> TagText {
    TagText { role: TextRole::Body, color: None, bold_color: None, strong: false, align: None }
}

fn has_icon(nodes: &[TagNode]) -> bool {
    nodes.iter().any(|n| match n {
        TagNode::Icon { .. } => true,
        TagNode::Box { nodes, .. } | TagNode::Row { nodes, .. } | TagNode::Grid { nodes, .. } => has_icon(nodes),
        _ => false,
    })
}

/// A text tag's own style on the words and icons it holds.
fn dress(nodes: &mut [TagNode], with: TagText) {
    for n in nodes {
        match n {
            TagNode::Text { style, .. } => *style = with,
            TagNode::Icon { color, .. } => *color = color.or(with.color),
            TagNode::Box { nodes, .. } | TagNode::Row { nodes, .. } | TagNode::Grid { nodes, .. } => dress(nodes, with),
            _ => {}
        }
    }
}

/// The words of a node inside a text tag with no icon.
fn words(node: TagNode) -> Option<String> {
    match node {
        TagNode::Text { markdown, .. } => Some(markdown),
        TagNode::Badge { label, color } => Some(badge_link(&label, color)),
        TagNode::Box { nodes, .. } | TagNode::Row { nodes, .. } | TagNode::Grid { nodes, .. } => Some(nodes.into_iter().filter_map(words).collect::<Vec<_>>().join("\n")).filter(|w| !w.is_empty()),
        TagNode::Divider | TagNode::Icon { .. } => None,
    }
}

/// `node` taking the width its row has left, when it holds words and names no size.
fn grown(node: TagNode) -> TagNode {
    match node {
        TagNode::Text { style, .. } if style.role != TextRole::Body || style.strong => node,
        TagNode::Text { .. } | TagNode::Grid { .. } => {
            let style = BoxStyle { fill: None, border: false, radius: 0., pad_x: 0., pad_y: 0., gap: 2., align: TagAlign::Start, grow: true, side: None };
            TagNode::Box { style, nodes: vec![node] }
        }
        TagNode::Box { style, nodes } => TagNode::Box { style: BoxStyle { grow: style.side.is_none(), ..style }, nodes },
        other => other,
    }
}

/// The bold words directly in a coloured box take its colour.
fn tint(nodes: &mut [TagNode], fill: TagColor) {
    for n in nodes {
        match n {
            TagNode::Text { style, .. } if style.role != TextRole::Caption && style.color.is_none() => {
                if style.strong { style.color = Some(fill) } else { style.bold_color = Some(fill) }
            }
            TagNode::Row { nodes, .. } => tint(nodes, fill),
            TagNode::Box { style, nodes } if style.fill.is_none() => tint(nodes, fill),
            _ => {}
        }
    }
}

fn box_style(t: &Tag) -> BoxStyle {
    let card = t.name == "card";
    // `<card variant="filled">` is a card on its surface.
    let fill = t.color("background").or_else(|| (t.flag("filled") || t.get("variant") == Some("filled")).then_some(TagColor::Surface));
    let border = if t.get("border").is_some() { t.flag("border") } else { card };
    let side = t.get("size").and_then(|s| s.trim_end_matches("px").parse::<f64>().ok()).filter(|s| *s > 0.).map(|s| s.clamp(16., 64.));
    let panel = card || border || fill.is_some();
    let pad = t.space("padding");
    let (x, y) = match (card, panel && side.is_none()) {
        (true, _) => (16., 14.),
        (_, true) => (12., 11.),
        _ => (0., 0.),
    };
    let radius = match t.get("radius") {
        Some("none") => 0.,
        Some("sm") => 4.,
        Some("md") => 8.,
        Some("lg") => 10.,
        Some("xl" | "2xl") => 12.,
        Some("full") => 999.,
        _ if card => 12.,
        _ if panel => 8.,
        _ => 0.,
    };
    BoxStyle {
        fill,
        border,
        radius,
        pad_x: pad.unwrap_or(x),
        pad_y: pad.unwrap_or(y),
        gap: t.space("gap").unwrap_or(if card { 12. } else { 2. }),
        align: t.align("align").or_else(|| t.align("textAlign")).unwrap_or(TagAlign::Start),
        grow: t.get("flex").is_some_and(|f| f != "0" && f != "none"),
        side,
    }
}

/// Tags nested deeper than this are read as their inner text, so no reply overflows a stack.
const DEEPEST: usize = 16;

/// The layout tags of a `wheel-tags` fence. `narrow` is a column too thin for parts side by side:
/// a grid stacks, a row's badges sit under its words, and its parts line up at the top.
#[uniffi::export]
pub fn reply_tags(source: String, narrow: bool) -> Vec<TagNode> {
    let root = Tag { name: "box".into(), attrs: vec![], close: false, void: false, len: 0 };
    let mut open = vec![Open::new(root)];
    let all: Vec<_> = pieces(&source).collect();
    for (n, (at, piece)) in all.iter().enumerate() {
        let deep = open.len() > DEEPEST;
        let top = open.last_mut().expect("the root stays open");
        let tag = match piece {
            Piece::Text(t) => {
                top.text.push_str(t);
                continue;
            }
            Piece::Tag(t) => t,
        };
        // A chip stays with the words around it until they are read together.
        if tag.name == "badge" {
            top.text.push_str(&source[*at..at + tag.len]);
            continue;
        }
        if !tag.known() {
            // A tag nobody knows gives its words; `<name>` on its own is what the writer typed.
            let paired = tag.void || tag.close || all[n + 1..].iter().any(|(_, p)| matches!(p, Piece::Tag(t) if t.close && t.name == tag.name));
            if !paired {
                top.text.push('\\');
                top.text.push_str(&source[*at..at + tag.len]);
            }
            continue;
        }
        if tag.close {
            if let Some(found) = open.iter().skip(1).rposition(|o| o.tag.name == tag.name) {
                while open.len() > found + 1 {
                    shut(&mut open);
                }
            }
            continue;
        }
        if tag.void {
            top.flush();
            match tag.name.as_str() {
                "divider" => top.nodes.push(TagNode::Divider),
                "icon" => {
                    if let Some(name) = tag.get("name").filter(|n| crate::icons::body(n).is_some()) {
                        let size = match tag.get("size") {
                            Some("sm") => 14.,
                            Some("lg") => 18.,
                            Some("xl") => 22.,
                            Some(px) => px.trim_end_matches("px").parse::<f64>().ok().filter(|s| (8. ..=48.).contains(s)).unwrap_or(16.),
                            None => 16.,
                        };
                        top.nodes.push(TagNode::Icon { name: name.to_owned(), color: tag.color("color"), size });
                    }
                }
                _ => {}
            }
            continue;
        }
        if !deep {
            top.flush();
            open.push(Open::new(tag.clone()));
        }
    }
    while open.len() > 1 {
        shut(&mut open);
    }
    let mut nodes = match open.pop().and_then(Open::close) {
        Some(TagNode::Box { nodes, .. }) => nodes,
        _ => vec![],
    };
    if narrow {
        nodes.iter_mut().for_each(stack);
    }
    nodes
}

/// Close the innermost open tag into its parent.
fn shut(open: &mut Vec<Open>) {
    if let (Some(done), Some(parent)) = (open.pop(), open.last_mut()) {
        parent.nodes.extend(done.close());
    }
}

/// The space between a row's words and the chips stacked under them.
const CHIPS_ABOVE: f64 = 6.;

/// A row's words: a box that takes the slack, or the one in a row beside its icon.
fn words_box(node: &mut TagNode) -> Option<(&mut BoxStyle, &mut Vec<TagNode>)> {
    match node {
        TagNode::Box { style, nodes } if style.grow => Some((style, nodes)),
        TagNode::Row { nodes, .. } => nodes.iter_mut().find_map(words_box),
        _ => None,
    }
}

/// `node` laid out for a narrow column.
fn stack(node: &mut TagNode) {
    match node {
        TagNode::Grid { columns, nodes, .. } => {
            *columns = 1;
            nodes.iter_mut().for_each(stack);
        }
        TagNode::Row { nodes, align, .. } => {
            if let Some(at) = nodes.iter_mut().position(|n| words_box(n).is_some()) {
                let (chips, rest): (Vec<_>, Vec<_>) = nodes.drain(at + 1..).partition(|n| matches!(n, TagNode::Badge { .. }));
                nodes.extend(rest);
                if let (Some((style, under)), false) = (words_box(&mut nodes[at]), chips.is_empty()) {
                    // The words keep their own spacing; the chips sit further from them.
                    let words = BoxStyle { fill: None, border: false, radius: 0., pad_x: 0., pad_y: 0., gap: style.gap, align: style.align, grow: false, side: None };
                    let lines = std::mem::take(under);
                    under.push(TagNode::Box { style: words, nodes: lines });
                    style.gap = CHIPS_ABOVE;
                    under.push(TagNode::Row { gap: 6., align: TagAlign::Center, justify: TagAlign::Start, nodes: chips });
                }
            }
            nodes.iter_mut().for_each(stack);
            // Words of several lines wrap here: what is beside them stays by the first.
            let tall = nodes.iter().any(|n| match n {
                TagNode::Box { style, nodes } => style.side.is_none() && nodes.len() > 1,
                TagNode::Row { align, .. } => *align == TagAlign::Start,
                _ => false,
            });
            if tall && *align == TagAlign::Center {
                *align = TagAlign::Start;
            }
        }
        TagNode::Box { nodes, .. } => nodes.iter_mut().for_each(stack),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(s: &str) -> Vec<TagNode> {
        reply_tags(s.to_owned(), false)
    }

    /// The shape and words of a tree, one line: easier to read than the records.
    fn shape(nodes: &[TagNode]) -> String {
        nodes.iter().map(|n| match n {
            TagNode::Box { style, nodes } => format!("box{}[{}]", if style.grow { "+" } else { "" }, shape(nodes)),
            TagNode::Row { nodes, .. } => format!("row[{}]", shape(nodes)),
            TagNode::Grid { columns, nodes, .. } => format!("grid{columns}[{}]", shape(nodes)),
            TagNode::Divider => "divider".into(),
            TagNode::Icon { name, .. } => format!("icon:{name}"),
            TagNode::Badge { label, color } => format!("badge:{label}:{}", color.name()),
            TagNode::Text { markdown, style } => format!("{}{markdown:?}", if style.role == TextRole::Caption { "caption" } else { "" }),
        }).collect::<Vec<_>>().join(" ")
    }

    const ROW: &str = "<card>\n  <row align=\"center\">\n    <box background=\"green\" size=\"36px\"><icon name=\"paintbrush\" size=\"lg\"/></box>\n    <box flex={1}>\n      **`/ui refine`**\n\n      <caption>Improve it</caption>\n    </box>\n    <badge color=\"success\">No AI</badge>\n  </row>\n  <divider/>\n</card>";

    #[test]
    fn a_card_of_icon_rows_nests() {
        assert_eq!(shape(&tree(ROW)), r#"box[row[box[icon:paintbrush] box+["**`/ui refine`**" caption"Improve it"] badge:No AI:green] divider]"#);
        // On a narrow column the badge goes under the words.
        assert_eq!(shape(&reply_tags(ROW.into(), true)), r#"box[row[box[icon:paintbrush] box+[box["**`/ui refine`**" caption"Improve it"] row[badge:No AI:green]]] divider]"#);
        // So does one beside a row that holds the icon and the words.
        let nested = "<row justify=\"between\"><row><box size=\"36\"><icon name=\"search\"/></box><box>**Find**</box></row><badge color=\"green\">Low</badge></row>";
        assert_eq!(shape(&reply_tags(nested.into(), true)), r#"row[row[box[icon:search] box+[box["**Find**"] row[badge:Low:green]]]]"#);
        let align = |narrow| match &reply_tags(ROW.into(), narrow)[0] {
            TagNode::Box { nodes, .. } => match nodes[0] {
                TagNode::Row { align, .. } => align,
                _ => panic!(),
            },
            _ => panic!(),
        };
        assert_eq!((align(false), align(true)), (TagAlign::Center, TagAlign::Start));
        let grid = "<grid columns=\"3\"><grid-item>a</grid-item><grid-item>b</grid-item></grid>";
        assert_eq!(shape(&tree(grid)), r#"grid3[box["a"] box["b"]]"#);
        assert_eq!(shape(&reply_tags(grid.into(), true)), r#"grid1[box["a"] box["b"]]"#);
    }

    #[test]
    fn attributes_read_in_every_form_and_unknown_values_are_the_default() {
        for gap in ["{3}", "\"3\"", "'3'", "3", "{\"3\"}", "\"12px\"", "md"] {
            let TagNode::Box { style, .. } = &tree(&format!("<box gap={gap} background=\"#ff0000\" border>x</box>"))[0] else { panic!() };
            assert_eq!((style.gap, style.fill, style.border), (12., None, true), "{gap}");
        }
        let TagNode::Box { style, nodes } = &tree("<box background=\"warning\">**Bold** words</box>")[0] else { panic!() };
        assert_eq!(style.fill, Some(TagColor::Amber));
        let TagNode::Text { style, .. } = &nodes[0] else { panic!() };
        assert_eq!((style.bold_color, style.color), (Some(TagColor::Amber), None));
    }

    #[test]
    fn unknown_and_broken_tags_keep_their_words() {
        assert_eq!(shape(&tree("<card><blink>still here</blink> and `<box>` and <id></card>")), r#"box["still here and `<box>` and \\<id>"]"#);
        assert_eq!(shape(&tree("<card><row>one</card>")), r#"box[row[box+["one"]]]"#);
        assert_eq!(shape(&tree("<card>one</row></card>")), r#"box["one"]"#);
        assert_eq!(shape(&tree("<card><icon name=\"no-such-icon\"/>words</card>")), r#"box["words"]"#);
        let deep = "<box>".repeat(5000) + "end";
        assert!(shape(&tree(&deep)).contains("end"));
    }

    #[test]
    fn a_card_still_streaming_draws_what_has_come() {
        for cut in (0..ROW.len()).filter(|n| ROW.is_char_boundary(*n)) {
            let seen = shape(&tree(whole(&ROW[..cut])));
            assert!(!seen.contains('<'), "{cut}: {seen}");
        }
        assert_eq!(whole("Text\n<ca"), "Text\n");
        assert_eq!(whole("| a | <badge col"), "| a | ");
        assert_eq!(whole("<card>words</ca"), "<card>words");
        for (cut, left) in [("a <badge color=\"gr", "a "), ("<card><row gap=3 al", "<card>"), ("<box flex={", ""), ("<card>\n<icon name=\"x\" /", "<card>\n")] {
            assert_eq!(whole(cut), left);
        }
        for stays in ["Set i <row in the loop.\n\nMore words", "for n<text.len()", "if x <box.width", "<card>x</card>\n\ni <row count", "<card>a < b", "<card>x</card> y <b", "a < b", "x <b", "`<card`", "```\n<card", "Vec<T"] {
            assert_eq!(whole(stays), stays);
        }
    }

    #[test]
    fn words_beside_an_icon_or_a_chip_stay_on_its_line() {
        assert_eq!(shape(&tree("<box><icon name=\"check\"/> Done\n</box>")), r#"box[row[icon:check box+["Done"]]]"#);
        assert_eq!(shape(&tree("<box>**Name** <badge color=\"info\">New</badge></box>")), r#"box["**Name** [New](wheel://badge/blue)"]"#);
        assert_eq!(shape(&tree("<box><badge>A</badge> <badge>B</badge></box>")), r#"box[row[badge:A:slate badge:B:slate]]"#);
    }

    #[test]
    fn a_preview_has_the_words_alone() {
        assert_eq!(without_tags("<card>\n  **Title** <badge>New</badge>\n</card>".into()), "**Title** New\n");
        assert_eq!(without_tags("a <pane> and `<card>`".into()), "a <pane> and `<card>`");
        assert_eq!(without_tags("<grid><box>One</box><box>Two</box></grid>".into()), "One\n\nTwo");
        assert_eq!(without_tags("<card>**Find**\n<caption>Read it</caption> <badge>Low</badge></card>".into()), "**Find**\n\nRead it\n\nLow");
        assert_eq!(without_tags("Done\n<card><ro".into()), "Done\n");
        let drawn = crate::marks::reply_markdown(format!("Before\n{ROW}\nAfter"), String::new());
        assert_eq!(unfold_tags(drawn), "Before\n\n**`/ui refine`**\n\nImprove it\n\nNo AI\n\nAfter");
    }

    #[test]
    fn a_tag_named_in_a_sentence_stays_in_the_preview() {
        for stays in ["Set the <title> element", "ssh <box> then wait", "An Option<text> value", "- the <row> tag"] {
            assert_eq!(without_tags(stays.into()), stays);
        }
        assert_eq!(without_tags("<card>a</card> <card>b</card> and <text>".into()), "a\n\nb\n\nand <text>");
        assert_eq!(without_tags("> [!NOTE]\n> <card>y</card>".into()), "> [!NOTE]\n>\n\ny");
    }

    #[test]
    fn an_icon_in_a_caption_sits_beside_its_words() {
        let nodes = tree("<box><caption><icon name=\"clock\"/> 5 min</caption></box>");
        assert_eq!(shape(&nodes), r#"box[box[row[icon:clock box+[caption"5 min"]]]]"#);
    }

    #[test]
    fn a_block_ends_at_its_close_or_the_next_heading() {
        assert_eq!(span("<card>a</card> after"), 14);
        assert_eq!(span("<card>`</card>` b</card>\nx"), 24);
        assert_eq!(span("<icon name=\"check\"/> Done\nnext"), 25);
        assert_eq!(span("<card>\nnever closed\n## Next\nmore"), 20);
        assert_eq!(span("<card>\nstill coming"), 19);
        let script = "<card>\n```sh\n# install\n```\n";
        assert_eq!(span(script), script.len());
        assert!(opens("  <card gap={3}>") && !opens("<badge>x</badge>") && !opens("    <card>") && !opens("<https://a.b>") && !opens("<div>"));
    }

    #[test]
    fn a_lone_backtick_in_a_block_does_not_hide_its_close() {
        for after in ["\n\nThen run `make`.", "\nThen run `make`.", " Then run `make`."] {
            let block = "<card>\nPress ` to open.\n</card>";
            assert_eq!(span(&format!("{block}{after}")), block.len(), "{after:?}");
        }
        // A code span may still cross a line, and hides the tag it names.
        let block = "<card>\nWrite `a\nb </card>` here.\n</card>";
        assert_eq!(span(&format!("{block}\n\nAfter")), block.len());
    }

    #[test]
    fn every_colour_reads_on_its_fill() {
        let lum = |c: u32| {
            let f = |s: u32| { let v = f64::from(c >> s & 255) / 255.; if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } };
            0.2126 * f(16) + 0.7152 * f(8) + 0.0722 * f(0)
        };
        let ratio = |a: u32, b: u32| (lum(a).max(lum(b)) + 0.05) / (lum(a).min(lum(b)) + 0.05);
        for name in ["surface", "slate", "green", "blue", "purple", "amber", "red"] {
            for dark in [true, false] {
                let s = tag_shades(TagColor::named(name).unwrap(), dark);
                assert!(ratio(s.wash, s.text) >= 4.5 && ratio(s.tile, s.on_tile) >= 4.5, "{name} {dark}: {} {}", ratio(s.wash, s.text), ratio(s.tile, s.on_tile));
            }
        }
    }
}
