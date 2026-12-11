//! `@` in the agent composer: the panes it offers across every server, the chip a pick leaves in
//! the draft, and what the agent receives. A chip is its own short tag, `[pane <server>/<pane>]`
//! with a no-break space in place of each space, so the draft stays a plain string, a copied
//! chip stays a chip and a chip that loses a character is plain text the agent can still read.
//! The view paints the chip over the tag; `Chips` maps each tag to the full block.
use crate::command_palette::query_score;
use crate::header;
use std::{collections::HashMap, ops::Range};
use wheel_proto::pane_ref::{PaneRef, TAG};

/// The space the tag keeps in place of each of its own, so a line break never splits a chip.
pub const NBSP: char = '\u{a0}';
const OPEN: &str = "[pane\u{a0}";

/// One pane the picker can offer, on one server.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    /// `local`, or a paired server's id (`Endpoint::server`).
    pub server_key: String,
    pub server_id: String,
    pub server_name: String,
    pub space_id: String,
    pub space_name: String,
    pub pane: String,
    pub name: String,
    pub kind: String,
    pub agent: Option<String>,
    pub program: String,
    pub folder: String,
    pub tile: header::Tile,
}

impl Candidate {
    /// The one line the picker's words are matched against.
    pub fn haystack(&self) -> String {
        let agent = self.agent.as_deref().unwrap_or("");
        [self.server_name.as_str(), &self.space_name, &self.name, &self.program, &self.folder, &self.pane, agent]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn reference(&self) -> PaneRef {
        PaneRef { server_name: self.server_name.clone(), server_id: self.server_id.clone(), pane: self.pane.clone(), agent: self.agent.clone(), name: self.name.clone() }
    }
}

/// The text after the `@` that starts a mention at the draft's end: an `@` that opens the draft
/// or follows whitespace, then anything but a line break or a leading space. The words may hold
/// spaces. None when the draft ends in no such mention.
pub fn query(draft: &str) -> Option<&str> {
    let at = draft.rmatch_indices('@').map(|(i, _)| i).find(|&i| draft[..i].chars().next_back().is_none_or(char::is_whitespace))?;
    let rest = &draft[at + 1..];
    (!rest.contains('\n') && !rest.starts_with(char::is_whitespace) && rest.chars().count() <= 60).then_some(rest)
}

/// The indexes into `all` that `query` keeps, best first. Words match in any order against each
/// pane's one line (the palette's matcher), across every server. A bare `@` keeps only this
/// space's panes, agents first. `here` is the agent's server key and space.
pub fn rank(query: &str, all: &[Candidate], here: (&str, &str)) -> Vec<usize> {
    let query = query.trim();
    let local = |c: &Candidate| c.server_key == here.0 && c.space_id == here.1;
    let mut kept: Vec<(usize, i32)> = all.iter().enumerate().filter_map(|(i, c)| {
        if query.is_empty() { local(c).then_some((i, 0)) } else { query_score(query, &c.haystack()).map(|s| (i, s)) }
    }).collect();
    kept.sort_by(|a, b| {
        let (ca, cb) = (&all[a.0], &all[b.0]);
        b.1.cmp(&a.1).then(cb.agent.is_some().cmp(&ca.agent.is_some())).then(local(cb).cmp(&local(ca))).then(a.0.cmp(&b.0))
    });
    kept.into_iter().map(|(i, _)| i).collect()
}

/// `text` cut into runs, each marked when it lies inside an occurrence of one of the query's
/// words (case ignored): what the list draws highlighted.
pub fn marked(text: &str, query: &str) -> Vec<(String, bool)> {
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = text.to_lowercase().chars().collect();
    let mut hit = vec![false; chars.len()];
    if lower.len() == chars.len() {
        for word in query.split_whitespace() {
            let w: Vec<char> = word.to_lowercase().chars().collect();
            if w.is_empty() || w.len() > lower.len() {
                continue;
            }
            for at in 0..=lower.len() - w.len() {
                if lower[at..at + w.len()] == w[..] {
                    hit[at..at + w.len()].iter_mut().for_each(|h| *h = true);
                }
            }
        }
    }
    let mut out: Vec<(String, bool)> = vec![];
    for (c, h) in chars.into_iter().zip(hit) {
        match out.last_mut() {
            Some((run, m)) if *m == h => run.push(c),
            _ => out.push((c.to_string(), h)),
        }
    }
    out
}

/// `[pane dev/p19500]` with no-break spaces: the chip's text in the draft and, with plain spaces,
/// in the sentence the agent reads.
pub fn chip_tag(r: &PaneRef) -> String {
    let word = |s: &str| s.chars().map(|c| if c.is_whitespace() || matches!(c, '[' | ']') { '-' } else { c }).collect::<String>();
    let server = if r.server_name.trim().is_empty() { word(&r.server_id) } else { word(&r.server_name) };
    format!("{OPEN}{server}/{}]", word(&r.pane))
}

/// Where each chip tag sits in `draft`, in order.
pub fn chips(draft: &str) -> Vec<Range<usize>> {
    let mut out = vec![];
    let mut from = 0;
    while let Some(at) = draft[from..].find(OPEN) {
        let start = from + at;
        let Some(len) = draft[start..].find(']') else { break };
        let inner = &draft[start + OPEN.len()..start + len];
        let end = start + len + 1;
        if inner.contains('/') && !inner.contains(['\n', ' ', '[']) {
            out.push(start..end);
            from = end;
        } else {
            from = start + OPEN.len();
        }
    }
    out
}

/// After an edit turned `old` into `new` by deleting text, the rest of a chip the deletion cut
/// into, in `new`'s bytes: removing it takes the whole chip out. None when no chip was cut.
pub fn leftover(old: &str, new: &str) -> Option<Range<usize>> {
    if new.len() >= old.len() {
        return None;
    }
    let (ob, nb) = (old.as_bytes(), new.as_bytes());
    let mut p = ob.iter().zip(nb).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(p) {
        p -= 1;
    }
    let mut s = ob.iter().rev().zip(nb.iter().rev()).take_while(|(a, b)| a == b).count().min(new.len() - p);
    while !old.is_char_boundary(old.len() - s) {
        s -= 1;
    }
    let cut_end = old.len() - s;
    let chip = chips(old).into_iter().find(|r| r.start < cut_end && r.end > p)?;
    let range = chip.start.min(p)..p + chip.end.saturating_sub(cut_end);
    (!range.is_empty()).then_some(range)
}

/// `draft` with the mention at its end (`@` and what follows) replaced by `tag` and a space.
pub fn accepted(draft: &str, tag: &str) -> String {
    let rest = query(draft).map_or(0, |q| q.len() + 1);
    format!("{}{tag} ", &draft[..draft.len() - rest])
}

/// The chip that ends exactly at byte `cursor`, which a Backspace there removes whole.
pub fn chip_before(draft: &str, cursor: usize) -> Option<Range<usize>> {
    chips(draft).into_iter().find(|r| r.end == cursor)
}

/// A pasted reference block: its first line is the tag, then its command lines.
fn is_block_line(line: &str) -> bool {
    ["read:", "ask:", "state:", "type:", "page:", "shot:"].iter().any(|p| line.starts_with(p))
}

/// A piece of a sent message: plain text, or the pane a chip names.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Text(String),
    Pane(PaneRef),
}

/// A sent message as the chat draws it: the reference blocks `Chips::expand` put at its end are
/// dropped, and each `[pane <server>/<pane>]` tag they belong to becomes the pane's chip. None
/// when the message holds no block, so a tag typed by hand stays text.
pub fn history(text: &str) -> Option<Vec<Piece>> {
    if !text.contains(TAG) {
        return None;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let (mut body, mut refs) = (vec![], vec![]);
    let mut i = 0;
    while i < lines.len() {
        match PaneRef::parse_tag(lines[i]) {
            Some(r) => {
                refs.push(r);
                i += 1;
                while i < lines.len() && is_block_line(lines[i].trim_start()) {
                    i += 1;
                }
            }
            None => {
                body.push(lines[i]);
                i += 1;
            }
        }
    }
    if refs.is_empty() {
        return None;
    }
    let body = body.join("\n");
    let body = body.trim_end();
    let mut pieces = vec![];
    let mut rest = body;
    while let Some((at, r, len)) = refs.iter().filter_map(|r| {
        let tag = chip_tag(r).replace(NBSP, " ");
        rest.find(&tag).map(|at| (at, r, tag.len()))
    }).min_by_key(|(at, ..)| *at) {
        if at > 0 {
            pieces.push(Piece::Text(rest[..at].to_owned()));
        }
        pieces.push(Piece::Pane(r.clone()));
        rest = &rest[at + len..];
    }
    if !rest.is_empty() {
        pieces.push(Piece::Text(rest.to_owned()));
    }
    // A block whose tag the text never names (pasted alone) still shows its chip.
    for r in &refs {
        if !pieces.contains(&Piece::Pane(r.clone())) {
            pieces.push(Piece::Pane(r.clone()));
        }
    }
    Some(pieces)
}

/// What a draft holds for each chip: the reference and the block the agent gets for it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chips(HashMap<String, (PaneRef, String)>);

impl Chips {
    /// Remember `r` and its `block`; returns the tag that stands for them in the draft.
    pub fn add(&mut self, r: &PaneRef, block: String) -> String {
        let tag = chip_tag(r);
        self.0.insert(tag.clone(), (r.clone(), block));
        tag
    }

    pub fn get(&self, tag: &str) -> Option<&PaneRef> {
        self.0.get(tag).map(|(r, _)| r)
    }

    /// `text` with each pasted reference block (the `wheel-pane:` line and the command lines
    /// after it) replaced by its chip; none when it holds no block.
    pub fn collapse(&mut self, text: &str) -> Option<String> {
        if !text.contains(TAG) {
            return None;
        }
        let lines: Vec<&str> = text.split('\n').collect();
        let mut out: Vec<String> = vec![];
        let mut found = false;
        let mut i = 0;
        while i < lines.len() {
            // The block's tag line may follow text on the same line (a paste after "see ").
            let at = lines[i].find(TAG).filter(|&at| lines[i][..at].is_empty() || lines[i][..at].ends_with(char::is_whitespace));
            let tag = at.and_then(|at| PaneRef::parse_tag(&lines[i][at..]).map(|r| (r, lines[i][..at].to_owned())));
            if let Some((r, before)) = tag {
                let mut j = i + 1;
                while j < lines.len() && is_block_line(lines[j].trim_start()) {
                    j += 1;
                }
                let first = &lines[i][before.len()..];
                let block = std::iter::once(first).chain(lines[i + 1..j].iter().copied()).map(str::trim).collect::<Vec<_>>().join("\n");
                let chip = self.add(&r, block);
                // The chip takes the block's place in its line, and a space after it.
                out.push(format!("{before}{chip} "));
                found = true;
                i = j;
            } else {
                out.push(lines[i].to_owned());
                i += 1;
            }
        }
        found.then(|| out.join("\n"))
    }

    /// The message the agent receives: each known chip as its short tag with plain spaces, then
    /// each distinct pane's block once, in the order the panes first appear.
    pub fn expand(&self, draft: &str) -> String {
        let mut text = String::new();
        let mut blocks: Vec<&str> = vec![];
        let mut seen: Vec<&str> = vec![];
        let mut at = 0;
        for range in chips(draft) {
            let tag = &draft[range.clone()];
            let Some((_, block)) = self.0.get(tag) else { continue };
            text.push_str(&draft[at..range.start]);
            text.push_str(&tag.replace(NBSP, " "));
            at = range.end;
            if !seen.contains(&tag) {
                seen.push(tag);
                blocks.push(block);
            }
        }
        text.push_str(&draft[at..]);
        if blocks.is_empty() {
            return text;
        }
        format!("{}\n\n{}", text.trim_end(), blocks.join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(server: &str, space: &str, pane: &str, name: &str, agent: Option<&str>) -> Candidate {
        Candidate {
            server_key: server.into(), server_id: format!("{server}-id"), server_name: server.into(), space_id: space.into(), space_name: space.into(),
            pane: pane.into(), name: name.into(), kind: if agent.is_some() { "agent" } else { "terminal" }.into(), agent: agent.map(Into::into),
            program: String::new(), folder: "/work".into(), tile: header::kind_tile("terminal", None),
        }
    }

    fn r(name: &str) -> PaneRef {
        PaneRef { server_name: "dev".into(), server_id: "id-1".into(), pane: "p19500".into(), agent: Some("w1".into()), name: name.into() }
    }

    #[test]
    fn a_mention_opens_at_an_at_that_starts_a_word() {
        assert_eq!(query("@"), Some(""));
        assert_eq!(query("look at @dev ag"), Some("dev ag"));
        assert_eq!(query("mail a@b.c"), None, "an at inside a word is not a mention");
        assert_eq!(query("@ hello"), None);
        assert_eq!(query("@dev\nmore"), None);
        assert_eq!(query("plain"), None);
    }

    #[test]
    fn words_match_in_any_order_and_a_bare_at_lists_only_this_space() {
        let all = vec![
            cand("mac", "other", "p1", "build", None),
            cand("dev", "wheel", "p2", "shell", None),
            cand("dev", "wheel", "p3", "design", Some("w3")),
            cand("mac", "other", "p4", "notes", Some("w4")),
        ];
        assert_eq!(rank("", &all, ("dev", "wheel")), [2, 1], "only this space, the agent first");
        assert_eq!(rank("design dev", &all, ("dev", "wheel")), [2]);
        assert_eq!(rank("dev design", &all, ("dev", "wheel")), [2]);
        assert!(rank("zzzz", &all, ("dev", "wheel")).is_empty());
    }

    #[test]
    fn a_picked_mention_becomes_a_chip_tag_the_parser_finds() {
        let tag = chip_tag(&r("Pane reference design"));
        assert_eq!(tag, "[pane\u{a0}dev/p19500]");
        let draft = accepted("see @dev des", &tag);
        assert_eq!(draft, format!("see {tag} "));
        assert_eq!(chips(&draft), vec![4..4 + tag.len()]);
        assert_eq!(chip_before(&format!("see {tag}"), 4 + tag.len()), Some(4..4 + tag.len()));
        assert_eq!(chip_before(&draft, draft.len()), None, "the space after the chip is not the chip");
    }

    #[test]
    fn a_sent_message_shows_its_chip_and_hides_its_block() {
        let mut chips_table = Chips::default();
        let rf = r("moonlight B");
        let tag = chips_table.add(&rf, format!("{}\nshot: wheel pane shot p19500 <file.png>", rf.tag()));
        let sent = chips_table.expand(&format!("see {tag} now"));
        assert_eq!(history(&sent), Some(vec![Piece::Text("see ".into()), Piece::Pane(rf.clone()), Piece::Text(" now".into())]));
        assert_eq!(history("plain [pane dev/p1] text"), None);
    }

    #[test]
    fn deleting_a_character_of_a_chip_leaves_its_rest_to_remove() {
        let tag = chip_tag(&r(""));
        let old = format!("a {tag} b");
        let backspaced = format!("a {} b", &tag[..tag.len() - 1]);
        assert_eq!(leftover(&old, &backspaced), Some(2..tag.len() + 1));
        let first_gone = format!("a {} b", &tag[1..]);
        assert_eq!(leftover(&old, &first_gone), Some(2..tag.len() + 1));
        assert_eq!(leftover(&old, "a  b"), None, "a chip deleted whole leaves nothing");
        assert_eq!(leftover(&old, &format!("a {tag}b")), None, "the space after it is not part of it");
        assert_eq!(leftover(&old, &format!("{old}x")), None);
    }

    #[test]
    fn the_words_typed_are_marked_in_the_name_in_any_case() {
        assert_eq!(marked("Pane design", "des PANE"), [("Pane".to_owned(), true), (" ".to_owned(), false), ("des".to_owned(), true), ("ign".to_owned(), false)]);
        assert_eq!(marked("abc", ""), [("abc".to_owned(), false)]);
        assert!(marked("", "zzzq").is_empty(), "a word longer than the text, or text with nothing in it, marks nothing");
        assert_eq!(marked("ab", "abc"), [("ab".to_owned(), false)]);
    }

    #[test]
    fn a_typed_tag_with_plain_spaces_is_not_a_chip() {
        assert!(chips("[pane dev/p1]").is_empty());
        assert!(chips("[pane\u{a0}devp1]").is_empty());
    }

    #[test]
    fn a_pasted_block_collapses_to_its_chip_and_a_second_paste_adds_no_block() {
        let block = r("Pane reference design").block("agent");
        let mut chips_table = Chips::default();
        let draft = chips_table.collapse(&format!("look at\n{block}\nthanks")).expect("a block");
        let tag = chip_tag(&r(""));
        assert_eq!(draft, format!("look at\n{tag} \nthanks"));
        assert!(chips_table.collapse("no block here").is_none());
        let after_text = chips_table.collapse(&format!("see {block}")).expect("a block after text on its line");
        assert_eq!(after_text, format!("see {tag} "));
        assert!(chips_table.collapse("a notwheel-pane: x").is_none(), "the tag must start a word");
        let twice = format!("{tag} and {tag} again");
        let sent = chips_table.expand(&twice);
        assert_eq!(sent.matches("wheel-pane:").count(), 1, "one block for a pane named twice: {sent}");
        assert!(sent.starts_with("[pane dev/p19500] and [pane dev/p19500] again\n\nwheel-pane: dev "));
        assert!(sent.contains("agent read w1"));
    }

    #[test]
    fn a_draft_without_known_chips_goes_out_as_typed() {
        let table = Chips::default();
        assert_eq!(table.expand("read @README.md and [pane\u{a0}x/y]"), "read @README.md and [pane\u{a0}x/y]");
    }
}
