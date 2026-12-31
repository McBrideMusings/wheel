//! `@` in the agent composer: the panes it offers across every server, the chip a pick leaves in
//! the draft, and what the agent receives. In the draft and in the drawn message a chip is a tag
//! that reads as the chip does (room for the tile, the pane's name, its machine), so the text is
//! as wide as what is painted over it. The tag has a link tag's edges (`link_chips::ranges`);
//! `Chips` maps it to the pane, and `expand` writes `[pane <server>/<pane>]` and the block.
use crate::header;
use wheel_chat::mention;
pub use wheel_chat::mention::{MOST, PaneEntry, accepted, dim_line, marked, query};
use std::{cell::RefCell, collections::HashMap, ops::Range};
use wheel_proto::pane_ref::PaneRef;

pub use wheel_chat::pane_chips::{NBSP, chip_tag};
use wheel_chat::pane_chips::MessagePiece;

/// One pane the picker can offer, with the tile the Mac draws for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub entry: PaneEntry,
    pub tile: header::Tile,
}

impl std::ops::Deref for Candidate {
    type Target = PaneEntry;
    fn deref(&self) -> &PaneEntry {
        &self.entry
    }
}

/// `wheel_chat::mention::rank` over the Mac's candidates.
pub fn rank(query: &str, all: &[Candidate], here: (&str, &str)) -> Vec<usize> {
    mention::rank(query, &all.iter().map(|c| &c.entry).collect::<Vec<_>>(), here)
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
    let chip = crate::link_chips::ranges(old).into_iter().find(|r| r.start < cut_end && r.end > p)?;
    let range = chip.start.min(p)..p + chip.end.saturating_sub(cut_end);
    (!range.is_empty()).then_some(range)
}

/// The chip that ends exactly at byte `cursor`, which a Backspace there removes whole.
pub fn chip_before(draft: &str, cursor: usize) -> Option<Range<usize>> {
    crate::link_chips::ranges(draft).into_iter().find(|r| r.end == cursor)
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

/// The machine a chip names: the pane's, when it is not the one `here`, the agent's.
pub fn machine<'a>(r: &'a PaneRef, here: &str) -> Option<&'a str> {
    (r.server_id != here && !r.server_name.is_empty()).then_some(r.server_name.as_str())
}

/// What every pane tag starts with: a link tag's edge, the icon's room, and a mark no link tag has.
const START: &str = "\u{2063}\u{2003}\u{2062}";

/// The text a chip reading `name`, on `machine`, is painted over. No space in it can break a line.
fn face_tag(name: &str, machine: Option<&str>) -> String {
    let word = |s: &str| wheel_chat::links::link_label(s.replace(['\u{2063}', '\n'], " ")).replace(' ', "\u{a0}");
    let machine = machine.map(|m| format!("\u{a0}\u{2003}\u{a0}{}", word(m))).unwrap_or_default();
    format!("{START}\u{a0}{}{machine}\u{a0}\u{2063}", word(name))
}

/// The panes behind the tags made so far, each with the block the agent gets for it.
#[derive(Clone, Debug, Default, PartialEq)]
// A sent message makes its tags while it draws.
pub struct Chips(RefCell<HashMap<String, (PaneRef, String)>>);

impl Chips {
    /// Remember `r` and its `block`; returns the tag that reads `name` and `machine` for them.
    pub fn add(&self, r: &PaneRef, block: String, name: &str, machine: Option<&str>) -> String {
        let mut tag = face_tag(if name.is_empty() { &r.pane } else { name }, machine);
        let mut tags = self.0.borrow_mut();
        // Two panes that read the same keep tags apart.
        while tags.get(&tag).is_some_and(|(o, _)| (&o.server_id, &o.pane) != (&r.server_id, &r.pane)) {
            tag.push('\u{2062}');
        }
        tags.insert(tag.clone(), (r.clone(), block));
        tag
    }

    pub fn get(&self, tag: &str) -> Option<PaneRef> {
        self.0.borrow().get(tag).map(|(r, _)| r.clone())
    }

    /// The pane tags in `draft`, as each is sent.
    pub fn sent(&self, draft: &str) -> Vec<String> {
        crate::link_chips::ranges(draft).into_iter().filter_map(|range| self.get(&draft[range])).map(|r| chip_tag(&r).replace(NBSP, " ")).collect()
    }

    /// `text` with each pasted reference block as its chip (`wheel_chat::mention::collapse`).
    pub fn collapse(&self, text: &str, here: &str) -> Option<String> {
        mention::collapse(text, |r, block| self.add(r, block, &r.name, machine(r, here)))
    }

    /// The message the agent receives (`wheel_chat::mention::assemble`), from each chip this draft holds.
    pub fn expand(&self, draft: &str) -> String {
        let tags = self.0.borrow();
        mention::assemble(draft, crate::link_chips::ranges(draft).into_iter().filter_map(|range| {
            let (r, block) = tags.get(&draft[range.clone()])?;
            Some((range, r.clone(), block.clone()))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(server: &str, space: &str, pane: &str, name: &str, agent: Option<&str>) -> Candidate {
        Candidate { tile: header::kind_tile("terminal", None), entry: PaneEntry {
            server_key: server.into(), server_id: format!("{server}-id"), server_name: server.into(), space_id: space.into(), space_name: space.into(), session_name: "Main".into(), order: 0,
            pane: pane.into(), name: name.into(), kind: if agent.is_some() { "agent" } else { "terminal" }.into(), agent: agent.map(Into::into),
            program: String::new(), folder: "/work".into(),
        } }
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
        a.entry.session_name = "dusky-canyon".into();
        b.entry.session_name = "Main".into();
        let all = vec![a, b, c];
        assert_eq!(rank("wheel", &all, ("dev", "wheel")), [0, 2, 1], "this space's panes by name, then the pane named wheel in another space");
        assert_eq!(rank("dusky", &all, ("dev", "wheel")), [0], "the session's name is searched");
    }

    #[test]
    fn a_folder_or_id_match_gets_a_dim_line_naming_it() {
        let mut c = cand("dev", "wheel", "p31906", "search rows", Some("w9"));
        c.entry.program = "claude".into();
        assert_eq!(dim_line(&c, "search"), None, "the name matched; the row shows it");
        assert_eq!(dim_line(&c, "work"), Some("/work".into()));
        assert_eq!(dim_line(&c, "p31906"), Some("p31906".into()));
        assert_eq!(dim_line(&c, "claude"), Some("claude".into()));
        assert_eq!(dim_line(&c, "zzz"), None);
    }

    #[test]
    fn a_picked_mention_becomes_a_tag_that_reads_as_its_chip() {
        let chips = Chips::default();
        let pane = r("Pane reference design");
        let tag = chips.add(&pane, pane.block("agent"), &pane.name, None);
        assert!(tag.contains("Pane\u{a0}reference\u{a0}design") && !tag.contains(' '));
        assert_ne!(tag, chips.add(&pane, pane.block("agent"), &pane.name, Some("dev")), "another machine's chip is wider");
        let draft = accepted("see @dev des", &tag);
        assert_eq!(draft, format!("see {tag} "));
        assert_eq!(crate::link_chips::ranges(&draft), vec![4..4 + tag.len()]);
        assert_eq!(chip_before(&format!("see {tag}"), 4 + tag.len()), Some(4..4 + tag.len()));
        assert_eq!(chip_before(&draft, draft.len()), None, "the space after the chip is not the chip");
        assert_eq!(chips.sent(&draft), ["[pane dev/p19500]"]);
        let other = PaneRef { pane: "p2".into(), ..pane.clone() };
        assert_ne!(chips.add(&other, other.block("agent"), &other.name, None), tag, "two panes with one name");
    }

    #[test]
    fn deleting_a_character_of_a_chip_leaves_its_rest_to_remove() {
        let tag = Chips::default().add(&r("x"), String::new(), "x", None);
        let old = format!("a {tag} b");
        let edge = '\u{2063}'.len_utf8();
        let backspaced = format!("a {} b", &tag[..tag.len() - edge]);
        assert_eq!(leftover(&old, &backspaced), Some(2..2 + tag.len() - edge));
        let first_gone = format!("a {} b", &tag[edge..]);
        assert_eq!(leftover(&old, &first_gone), Some(2..2 + tag.len() - edge));
        assert_eq!(leftover(&old, "a  b"), None, "a chip deleted whole leaves nothing");
        assert_eq!(leftover(&old, &format!("a {tag}b")), None, "the space after it is not part of it");
        assert_eq!(leftover(&old, &format!("{old}x")), None);
    }

    #[test]
    fn a_pasted_block_collapses_to_its_chip_and_a_second_paste_adds_no_block() {
        let pane = r("Pane reference design");
        let block = pane.block("agent");
        let table = Chips::default();
        let tag = table.add(&pane, block.clone(), &pane.name, None);
        let draft = table.collapse(&format!("look at\n{block}\nthanks"), "id-1").expect("a block");
        assert_eq!(draft, format!("look at\n{tag} \nthanks"));
        assert!(table.collapse("no block here", "id-1").is_none());
        let after_text = table.collapse(&format!("see {block}"), "id-1").expect("a block after text on its line");
        assert_eq!(after_text, format!("see {tag} "));
        assert!(table.collapse("a notwheel-pane: x", "id-1").is_none(), "the tag must start a word");
        let twice = format!("{tag} and {tag} again");
        let sent = table.expand(&twice);
        assert_eq!(sent.matches("wheel-pane:").count(), 1, "one block for a pane named twice: {sent}");
        assert!(sent.starts_with("[pane dev/p19500] and [pane dev/p19500] again\n\nwheel-pane: dev "));
        assert!(sent.contains("agent read w1"));
        assert_eq!(table.collapse(&sent, "id-1").as_deref(), Some(twice.as_str()), "a copied chip pastes back as it was");
    }

    #[test]
    fn the_words_typed_are_marked_in_the_name_in_any_case() {
        assert_eq!(marked("Pane design", "des PANE"), [("Pane".to_owned(), true), (" ".to_owned(), false), ("des".to_owned(), true), ("ign".to_owned(), false)]);
        assert_eq!(marked("abc", ""), [("abc".to_owned(), false)]);
        assert!(marked("", "zzzq").is_empty(), "a word longer than the text, or text with nothing in it, marks nothing");
        assert_eq!(marked("ab", "abc"), [("ab".to_owned(), false)]);
    }

    #[test]
    fn a_draft_without_known_chips_goes_out_as_typed() {
        let table = Chips::default();
        assert_eq!(table.expand("read @README.md and [pane\u{a0}x/y]"), "read @README.md and [pane\u{a0}x/y]");
    }
}
