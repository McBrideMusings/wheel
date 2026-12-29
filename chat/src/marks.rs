//! What a reply's Markdown draws beyond CommonMark, written back as Markdown both apps already draw:
//! a GitHub alert as a `wheel-alert-<kind>` fence, a block of layout tags as a `wheel-tags` one
//! (`tags`), a badge in a sentence or a cell as a link, a task box and a lettered option as links
//! that fill the composer, and a picture path alone on a line as an image.
use crate::tags;

const ALERTS: [&str; 5] = ["note", "tip", "important", "warning", "caution"];
/// The fence language of an alert, followed by its kind.
pub const ALERT_FENCE: &str = "wheel-alert-";
const TICK: &str = "wheel://tick/";
const PICK: &str = "wheel://pick/";

/// The reply as drawn. `draft` is the composer's text: a box whose line is in it shows ticked.
#[uniffi::export]
pub fn reply_markdown(markdown: String, draft: String) -> String {
    rewrite(tags::whole(&markdown), &draft, false)
}

/// The composer line a press on `url` stands for: `None` when the link is not one of these.
#[uniffi::export]
pub fn mark_line(url: String) -> Option<String> {
    if let Some(item) = url.strip_prefix(TICK) {
        return Some(format!("[x] {}", decode(item)));
    }
    url.strip_prefix(PICK).map(str::to_owned)
}

/// The draft's ticked lines: all of it that changes what a reply draws.
#[uniffi::export]
pub fn ticked_lines(draft: String) -> String {
    draft.lines().filter(|l| l.starts_with("[x] ")).collect::<Vec<_>>().join("\n")
}

/// `draft` with `line` added on a line of its own, or taken out when it is there already.
#[uniffi::export]
pub fn toggle_mark(draft: String, line: String) -> String {
    let mut lines: Vec<&str> = draft.lines().collect();
    match lines.iter().position(|l| *l == line) {
        Some(at) => {
            lines.remove(at);
        }
        None => lines.push(&line),
    }
    lines.join("\n")
}

fn run_of(s: &str, c: char) -> usize {
    s.chars().take_while(|x| *x == c).count()
}

/// The fence a line opens: its character and length.
fn fence_opening(line: &str) -> Option<(char, usize)> {
    let t = line.trim_start_matches(' ');
    let c = t.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let n = run_of(t, c);
    (n >= 3).then_some((c, n))
}

/// The text after a quote line's `>`, or `None` when the line is not one.
fn quoted(line: &str) -> Option<&str> {
    let t = line.trim_start_matches(' ');
    if line.len() - t.len() > 3 {
        return None;
    }
    t.strip_prefix('>').map(|r| r.strip_prefix(' ').unwrap_or(r))
}

fn alert_kind(line: &str) -> Option<&'static str> {
    let name = quoted(line)?.trim().strip_prefix("[!")?.strip_suffix(']')?.to_ascii_lowercase();
    ALERTS.into_iter().find(|k| *k == name)
}

/// `text` as the body of a `language` fence, longer than any fence inside it.
fn fenced(language: &str, text: &str) -> String {
    let ticks = "`".repeat(text.lines().map(|l| run_of(l.trim_start_matches(' '), '`')).max().unwrap_or(0).max(3) + 1);
    format!("{ticks}{language}\n{text}\n{ticks}")
}

/// `tagged` is the Markdown between two layout tags, whose own tags and badges are read with them.
fn rewrite(markdown: &str, draft: &str, tagged: bool) -> String {
    let lines: Vec<&str> = markdown.split('\n').collect();
    // Where each line starts in `markdown`.
    let starts: Vec<usize> = lines.iter().scan(0, |at, l| Some(std::mem::replace(at, *at + l.len() + 1))).collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut fence: Option<(char, usize)> = None;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if let Some((c, n)) = fence {
            let t = line.trim_start_matches(' ');
            let run = run_of(t, c);
            if run >= n && t[run..].trim().is_empty() {
                fence = None;
            }
            out.push(line.to_owned());
            continue;
        }
        if let Some(open) = fence_opening(line) {
            fence = Some(open);
            out.push(line.to_owned());
            continue;
        }
        let after_quote = i >= 2 && quoted(lines[i - 2]).is_some();
        if let Some(kind) = alert_kind(line).filter(|_| !after_quote) {
            let mut body = vec![];
            while i < lines.len() {
                let Some(text) = quoted(lines[i]) else { break };
                body.push(text);
                i += 1;
            }
            out.push(fenced(&format!("{ALERT_FENCE}{kind}"), &rewrite(&body.join("\n"), draft, false)));
            continue;
        }
        if !tagged && tags::opens(line) {
            let mut from = starts[i - 1];
            loop {
                let end = from + tags::span(&markdown[from..]);
                let block = tags::map_text(&markdown[from..end], |text| rewrite(text, draft, true));
                out.push(fenced(tags::TAGS_FENCE, &block));
                let line_end = markdown[end..].find('\n').map_or(markdown.len(), |n| end + n);
                let rest = markdown[end..line_end].trim_start();
                i = starts.partition_point(|s| *s <= line_end);
                if !tags::opens(rest) {
                    if !rest.trim().is_empty() {
                        out.push(rewrite(rest, draft, false));
                    }
                    break;
                }
                // Another block opens on the line this one closes on.
                from = line_end - rest.len();
            }
            continue;
        }
        let chipped = if tagged { line.to_owned() } else { tags::badges(line) };
        let line = chipped.as_str();
        out.push(task(line, draft).or_else(|| option(line)).or_else(|| picture(line)).unwrap_or_else(|| line.to_owned()));
    }
    out.join("\n")
}

/// A list line split after its marker: (indent and marker with their space, the rest).
fn list_item(line: &str) -> Option<(&str, &str)> {
    let t = line.trim_start_matches(' ');
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    let marker = match t.chars().next()? {
        '-' | '*' | '+' => 1,
        _ if digits > 0 && matches!(t[digits..].chars().next(), Some('.' | ')')) => digits + 1,
        _ => return None,
    };
    let rest = t[marker..].strip_prefix(' ')?;
    Some((&line[..line.len() - rest.len()], rest))
}

fn task(line: &str, draft: &str) -> Option<String> {
    let (lead, rest) = list_item(line)?;
    let done = match rest.get(..4)? {
        "[ ] " => false,
        "[x] " | "[X] " => true,
        _ => return None,
    };
    let item = rest[4..].trim_end();
    if done {
        return Some(format!("{lead}\u{2611} {item}"));
    }
    let ticked = format!("[x] {item}");
    let glyph = if draft.lines().any(|l| l == ticked) { '\u{2611}' } else { '\u{2610}' };
    Some(format!("{lead}[{glyph}]({TICK}{}) {item}", encode(item)))
}

/// `**7A. Title**` opening a line or a list item: the bold words become the link.
fn option(line: &str) -> Option<String> {
    let (lead, rest) = list_item(line).unwrap_or_else(|| {
        let t = line.trim_start_matches(' ');
        (&line[..line.len() - t.len()], t)
    });
    let inner = rest.strip_prefix("**")?;
    let digits = inner.chars().take_while(char::is_ascii_digit).count();
    if !(1..=2).contains(&digits) {
        return None;
    }
    let mut after = inner[digits..].chars();
    let letter = after.next().filter(char::is_ascii_uppercase)?;
    if !matches!(after.next(), Some('.' | ')')) {
        return None;
    }
    let close = inner.find("**")?;
    let (bold, tail) = (&inner[..close], &inner[close..]);
    let key = format!("{}{letter}", &inner[..digits]);
    // Brackets or code in the words would break the link's own text: link the key alone.
    if bold.contains(['[', ']', '`']) {
        let at = digits + 2;
        return Some(format!("{lead}**[{}]({PICK}{key}){}{tail}", &bold[..at], &bold[at..]));
    }
    Some(format!("{lead}**[{bold}]({PICK}{key}){tail}"))
}

/// A line that is only a local picture or video path, bare or in backticks, or its web address.
fn picture(line: &str) -> Option<String> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let mut path = line.trim();
    let quoted = path.len() > 2 && path.starts_with('`') && path.ends_with('`');
    if quoted {
        path = &path[1..path.len() - 1];
    }
    let web = !quoted && (path.starts_with("http://") || path.starts_with("https://"));
    let local = path.starts_with('/') || path.starts_with("~/") || path.starts_with("./");
    let spaced = !quoted && path.contains(char::is_whitespace);
    let named = if web { &path[..path.find(['?', '#']).unwrap_or(path.len())] } else { path };
    let kind = named.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())?;
    if !(local || web) || spaced || path.contains('`') || !matches!(kind.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "mp4" | "m4v" | "mov") {
        return None;
    }
    let target = if web { path.replace('(', "%28").replace(')', "%29") } else { encode(path) };
    Some(format!("{}![]({target})", &line[..indent]))
}

/// Percent-encodes what a Markdown destination or a URL path reads specially.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let byte = (bytes[i] == b'%').then(|| s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(byte.unwrap_or(bytes[i]));
        i += if byte.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(md: &str) -> String {
        reply_markdown(md.to_owned(), String::new())
    }

    #[test]
    fn a_line_that_is_only_a_video_path_draws_as_a_picture_does() {
        assert_eq!(drawn("/a/clip.mp4"), "![](/a/clip.mp4)");
        assert_eq!(drawn("`~/a b/Video.MOV`"), "![](~/a%20b/Video.MOV)");
        assert_eq!(drawn("/a/clip.webm"), "/a/clip.webm");
    }

    #[test]
    fn alerts_become_fences_and_other_quotes_stay() {
        for kind in ALERTS {
            let md = format!("> [!{}]\n> Do **this**.", kind.to_uppercase());
            assert_eq!(drawn(&md), format!("````wheel-alert-{kind}\nDo **this**.\n````"));
        }
        assert_eq!(drawn("> quoted [!NOTE]"), "> quoted [!NOTE]");
        assert_eq!(drawn("> a\n> [!NOTE]"), "> a\n> [!NOTE]");
        assert_eq!(drawn("```\n> [!NOTE]\n- [ ] x\n/a.png\n```"), "```\n> [!NOTE]\n- [ ] x\n/a.png\n```");
    }

    #[test]
    fn a_block_of_tags_becomes_a_fence_with_its_marks_read() {
        assert_eq!(drawn("Before\n<card>\n  - [x] done\n</card>\nAfter"), "Before\n````wheel-tags\n<card>\n- \u{2611} done\n</card>\n````\nAfter");
        assert_eq!(drawn("<card>\n    > [!NOTE]\n    > Read <badge>this</badge>\n</card>"), "`````wheel-tags\n<card>\n````wheel-alert-note\nRead [this](wheel://badge/slate)\n````\n</card>\n`````");
        assert_eq!(drawn("<card>a</card> **b**"), "````wheel-tags\n<card>a\n</card>\n````\n**b**");
        assert_eq!(drawn("<card>a</card>\n\n<card>b"), "````wheel-tags\n<card>a\n</card>\n````\n\n````wheel-tags\n<card>b\n\n````");
        assert_eq!(drawn("| Build | <badge color=\"success\">Passed</badge> |"), "| Build | [Passed](wheel://badge/green) |");
    }

    #[test]
    fn prose_that_is_not_a_layout_tag_is_left_alone() {
        for stays in ["run `<card>` now", "wheel pane shot <pane> <file.png>", "Vec<String> and <https://a.b>", "```html\n<card>x</card>\n```", "<details>x</details>", "a `<badge>x</badge>`", "see <card> here"] {
            assert_eq!(drawn(stays), stays);
        }
    }

    #[test]
    fn a_box_fills_and_empties_the_composer() {
        let drawn_once = drawn("- [ ] Ship (50%)\n- [x] done");
        assert_eq!(drawn_once, "- [\u{2610}](wheel://tick/Ship%20%2850%25%29) Ship (50%)\n- \u{2611} done");
        let line = mark_line("wheel://tick/Ship%20%2850%25%29".into()).unwrap();
        assert_eq!(line, "[x] Ship (50%)");
        let draft = toggle_mark("hello".into(), line.clone());
        assert_eq!(draft, "hello\n[x] Ship (50%)");
        assert!(reply_markdown("- [ ] Ship (50%)".into(), draft.clone()).starts_with("- [\u{2611}]"));
        assert_eq!(toggle_mark(draft, line), "hello");
    }

    #[test]
    fn a_lettered_option_links_its_key() {
        assert_eq!(drawn("**7A. Keep it** \u{2014} my pick"), "**[7A. Keep it](wheel://pick/7A)** \u{2014} my pick");
        assert_eq!(drawn("- **1B) Use `x`**"), "- **[1B)](wheel://pick/1B) Use `x`**");
        assert_eq!(mark_line("wheel://pick/7A".into()).as_deref(), Some("7A"));
        assert_eq!(drawn("**7. Question**"), "**7. Question**");
        assert_eq!(drawn("see **7A. here**"), "see **7A. here**");
    }

    #[test]
    fn a_picture_path_alone_on_a_line_is_an_image() {
        assert_eq!(drawn("/tmp/a.png"), "![](/tmp/a.png)");
        assert_eq!(drawn("`~/My Shots/b (1).PNG`"), "![](~/My%20Shots/b%20%281%29.PNG)");
        assert_eq!(drawn("https://x.dev/a_(1).png?w=2"), "![](https://x.dev/a_%281%29.png?w=2)");
        for stays in ["see /tmp/a.png", "/tmp/a.txt", "a.png", "https://x.dev/a", "see https://x.dev/a.png", "/tmp/a b.png", "    /tmp/a.png"] {
            assert_eq!(drawn(stays), stays);
        }
    }
}
