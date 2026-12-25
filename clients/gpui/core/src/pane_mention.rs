//! `@` in the agent composer: the panes it offers across every server, the chip a pick leaves in
//! the draft, and what the agent receives. A chip is its own short tag, `[pane <server>/<pane>]`
//! with a no-break space in place of each space, so the draft stays a plain string, a copied
//! chip stays a chip and a chip that loses a character is plain text the agent can still read.
//! The view paints the chip over the tag; `Chips` maps each tag to the full block.
use crate::header;
use crate::pane_search::{self, Field, Subject};
use std::{collections::HashMap, ops::Range};
use wheel_proto::pane_ref::{PaneRef, TAG};

pub use wheel_chat::pane_chips::{NBSP, chip_tag};
use wheel_chat::pane_chips::{MessagePiece, OPEN, is_block_line};

/// One pane the picker can offer, on one server.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    /// `local`, or a paired server's id (`Endpoint::server`).
    pub server_key: String,
    pub server_id: String,
    pub server_name: String,
    pub space_id: String,
    pub space_name: String,
    /// The named group of spaces the pane's space is in (ADR-0021).
    pub session_name: String,
    /// Where the pane's space sits in the sidebar (`Subject::order`).
    pub order: usize,
    pub pane: String,
    pub name: String,
    pub kind: String,
    pub agent: Option<String>,
    pub program: String,
    pub folder: String,
    pub tile: header::Tile,
}

impl Candidate {
    /// What names the pane to a program: its id, its agent's id, the program it runs.
    fn ids(&self) -> [&str; 3] {
        [&self.pane, self.agent.as_deref().unwrap_or(""), &self.program]
    }

    fn subject<'a>(&'a self, ids: &'a [&'a str], here: bool) -> Subject<'a> {
        Subject { pane_name: &self.name, space_name: &self.space_name, session_name: &self.session_name, machine: &self.server_name, folder: &self.folder, ids, here, order: self.order, active_ms: 0 }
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

/// The indexes into `all` that `query` keeps, best first, by `pane_search::rank`: this space's
/// panes, then the other spaces in sidebar order, and inside a space a pane whose own name holds
/// the words before one that matches only through another field. A bare `@` lists only this
/// space's panes, agents first; another space's pane lists once a word is typed. `here` is the agent's server key and space.
pub fn rank(query: &str, all: &[Candidate], here: (&str, &str)) -> Vec<usize> {
    let query = query.trim();
    let local = |c: &Candidate| c.server_key == here.0 && c.space_id == here.1;
    if query.is_empty() {
        let mut kept: Vec<usize> = (0..all.len()).filter(|&i| local(&all[i])).collect();
        kept.sort_by_key(|&i| (all[i].agent.is_none(), i));
        return kept;
    }
    let ids: Vec<[&str; 3]> = all.iter().map(Candidate::ids).collect();
    let subjects: Vec<Subject> = all.iter().zip(&ids).map(|(c, ids)| c.subject(ids, local(c))).collect();
    pane_search::rank(&subjects, query).into_iter().map(|h| h.index).collect()
}

/// The dim line under a row whose words matched only the pane's folder or one of its ids: the
/// text that matched. None when the name, space, session or machine matched, which the row shows.
pub fn dim_line(c: &Candidate, query: &str) -> Option<String> {
    let ids = c.ids();
    let subject = c.subject(&ids, false);
    match pane_search::matched(&subject, query)? {
        Field::Folder => Some(c.folder.clone()),
        Field::Id => {
            let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
            ids.iter().find(|id| words.iter().any(|w| id.to_lowercase().contains(w))).map(|id| id.to_string())
        }
        _ => None,
    }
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
    let chip = chips(old).into_iter().chain(crate::link_chips::ranges(old)).find(|r| r.start < cut_end && r.end > p)?;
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
    chips(draft).into_iter().chain(crate::link_chips::ranges(draft)).find(|r| r.end == cursor)
}

/// A piece of a sent message: plain text, or the pane a chip names.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Text(String),
    Pane(PaneRef),
    Link(String),
}

/// A sent message as the chat draws it (`wheel_chat::pane_chips::message_pieces`).
pub fn history(text: &str) -> Option<Vec<Piece>> {
    Some(wheel_chat::pane_chips::message_pieces(text.to_owned())?.into_iter().map(|p| match p {
        MessagePiece::Text { text } => Piece::Text(text),
        MessagePiece::Pane { chip } => Piece::Pane(chip.into()),
        MessagePiece::Link { url } => Piece::Link(url),
    }).collect())
}

/// `pieces` split into display rows: a newline in a text piece ends the row, so a chip sits on
/// the line where it was picked. An empty row stands for a blank line.
pub fn rows(pieces: Vec<Piece>) -> Vec<Vec<Piece>> {
    let mut rows: Vec<Vec<Piece>> = vec![vec![]];
    for piece in pieces {
        match piece {
            Piece::Text(t) => {
                for (i, line) in t.split('\n').enumerate() {
                    if i > 0 {
                        rows.push(vec![]);
                    }
                    if !line.is_empty() {
                        rows.last_mut().unwrap().push(Piece::Text(line.to_owned()));
                    }
                }
            }
            chip => rows.last_mut().unwrap().push(chip),
        }
    }
    if rows.len() > 1 && rows.last().is_some_and(Vec::is_empty) {
        rows.pop();
    }
    rows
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
            server_key: server.into(), server_id: format!("{server}-id"), server_name: server.into(), space_id: space.into(), space_name: space.into(), session_name: "Main".into(), order: 0,
            pane: pane.into(), name: name.into(), kind: if agent.is_some() { "agent" } else { "terminal" }.into(), agent: agent.map(Into::into),
            program: String::new(), folder: "/work".into(), tile: header::kind_tile("terminal", None),
        }
    }

    fn t(s: &str) -> Piece {
        Piece::Text(s.into())
    }

    #[test]
    fn rows_keep_a_chip_on_its_line() {
        let c = || Piece::Pane(r("x"));
        // The reported message: text lines, a chip after a newline, text after it, a blank line.
        assert_eq!(
            rows(vec![t("nha\nuh\n"), c(), t(" talk\nartifact\n\nwrap up")]),
            vec![vec![t("nha")], vec![t("uh")], vec![c(), t(" talk")], vec![t("artifact")], vec![], vec![t("wrap up")]]
        );
        // Mid-line: text before and after share the chip's row.
        assert_eq!(rows(vec![t("see "), c(), t(" now")]), vec![vec![t("see "), c(), t(" now")]]);
        // Alone on a line, and two on one line.
        assert_eq!(rows(vec![c()]), vec![vec![c()]]);
        assert_eq!(rows(vec![c(), t(" "), c(), t("\n")]), vec![vec![c(), t(" "), c()]]);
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
    fn this_spaces_panes_list_before_a_pane_named_for_the_words_in_another_space() {
        let mut a = cand("dev", "wheel", "p1", "composer", None);
        let mut b = cand("dev", "other", "p2", "wheel gpui", None);
        let c = cand("dev", "wheel", "p3", "links", None);
        a.session_name = "dusky-canyon".into();
        b.session_name = "Main".into();
        let all = vec![a, b, c];
        assert_eq!(rank("wheel", &all, ("dev", "wheel")), [0, 2, 1], "this space's panes by name, then the pane named wheel in another space");
        assert_eq!(rank("dusky", &all, ("dev", "wheel")), [0], "the session's name is searched");
    }

    #[test]
    fn a_folder_or_id_match_gets_a_dim_line_naming_it() {
        let mut c = cand("dev", "wheel", "p31906", "search rows", Some("w9"));
        c.program = "claude".into();
        assert_eq!(dim_line(&c, "search"), None, "the name matched; the row shows it");
        assert_eq!(dim_line(&c, "work"), Some("/work".into()));
        assert_eq!(dim_line(&c, "p31906"), Some("p31906".into()));
        assert_eq!(dim_line(&c, "claude"), Some("claude".into()));
        assert_eq!(dim_line(&c, "zzz"), None);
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
