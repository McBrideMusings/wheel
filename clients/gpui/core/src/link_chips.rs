//! A pasted link in the Mac composer: the draft holds a short tag, the input paints the link's
//! chip over it, and the message the agent receives holds the link itself.
use std::{cell::RefCell, collections::HashMap, ops::Range};
use wheel_chat::links;

/// Opens and closes a tag; neither draws.
const EDGE: char = '\u{2063}';
/// Repeated after a tag to keep two links that read the same apart; draws nothing.
const SAME: char = '\u{2062}';
/// The tags made so far and the link each stands for, with the titles already fetched.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinkChips {
    // A sent message makes its tags while it draws.
    tags: RefCell<HashMap<String, String>>,
    titles: HashMap<String, String>,
}

/// Where each tag sits in `draft`, in order.
pub fn ranges(draft: &str) -> Vec<Range<usize>> {
    let mut out = vec![];
    let mut from = 0;
    while let Some(at) = draft[from..].find(EDGE).map(|at| from + at) {
        let inner = at + EDGE.len_utf8();
        let Some(len) = draft[inner..].find(EDGE) else { break };
        let mut end = inner + len + EDGE.len_utf8();
        if draft[inner..inner + len].contains('\n') {
            from = inner + len;
            continue;
        }
        end += draft[end..].chars().take_while(|&c| c == SAME).count() * SAME.len_utf8();
        out.push(at..end);
        from = end;
    }
    out
}

impl LinkChips {
    /// The link a tag stands for.
    pub fn url(&self, tag: &str) -> Option<String> {
        self.tags.borrow().get(tag).cloned()
    }

    /// `text` with each link as what its chip reads, for a title no chip can be drawn in.
    pub fn named(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for range in links::outside_code(text).collect::<Vec<_>>().into_iter().rev() {
            out.replace_range(range.clone(), &self.label(&text[range]));
        }
        out
    }

    /// What a chip for `url` reads: its page's title, else its host.
    pub fn label(&self, url: &str) -> String {
        links::link_label(self.titles.get(url).cloned().unwrap_or_else(|| links::link_host(url.to_owned())))
    }

    /// The tag for `url`: its title, else its host, after room for the icon. No space in it can
    /// break a line.
    pub fn tag(&self, url: &str) -> String {
        let name = self.label(url);
        let mut tag = format!("{EDGE}\u{2003}\u{a0}{}\u{a0}{EDGE}", name.replace(' ', "\u{a0}"));
        let mut tags = self.tags.borrow_mut();
        while tags.get(&tag).is_some_and(|u| u != url) {
            tag.push(SAME);
        }
        tags.insert(tag.clone(), url.to_owned());
        tag
    }

    /// `text` with the links that touch `within` as tags; none when there is no link there.
    pub fn collapse(&self, text: &str, within: Range<usize>) -> Option<String> {
        let found: Vec<Range<usize>> = links::outside_code(text).filter(|r| r.start < within.end && r.end > within.start).collect();
        if found.is_empty() {
            return None;
        }
        let mut out = text.to_owned();
        for range in found.into_iter().rev() {
            let tag = self.tag(&text[range.clone()]);
            out.replace_range(range, &tag);
        }
        Some(out)
    }

    /// `url`'s page is named `title`.
    pub fn titled(&mut self, url: &str, title: &str) {
        if !links::link_label(title.to_owned()).is_empty() {
            self.titles.insert(url.to_owned(), title.to_owned());
        }
    }

    /// The tags in `draft` that no longer read as their link's title, each with the tag that does.
    pub fn retitled(&self, draft: &str) -> Vec<(Range<usize>, String)> {
        let mut out = vec![];
        for range in ranges(draft) {
            let Some(url) = self.url(&draft[range.clone()]) else { continue };
            let tag = self.tag(&url);
            if tag != draft[range.clone()] {
                out.push((range, tag));
            }
        }
        out
    }

    /// The draft as the agent receives it: each known tag as its link.
    pub fn expand(&self, draft: &str) -> String {
        let mut out = String::new();
        let mut from = 0;
        for range in ranges(draft) {
            let Some(url) = self.url(&draft[range.clone()]) else { continue };
            out.push_str(&draft[from..range.start]);
            let spaced = links::link_between(out.clone(), url, draft[range.end..].to_owned());
            out.push_str(&spaced);
            from = range.end;
        }
        out + &draft[from..]
    }
}

/// The bytes of `new` that an edit of `old` added.
pub fn inserted(old: &str, new: &str) -> Range<usize> {
    let mut start = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b).count();
    while !new.is_char_boundary(start) {
        start -= 1;
    }
    let most = old.len().min(new.len()) - start;
    let mut same = old.bytes().rev().zip(new.bytes().rev()).take_while(|(a, b)| a == b).count().min(most);
    while !new.is_char_boundary(new.len() - same) {
        same -= 1;
    }
    start..new.len() - same
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasted_link_is_a_tag_until_it_is_sent() {
        let mut chips = LinkChips::default();
        let new = "see https://a.com/x now";
        let drafted = chips.collapse(new, inserted("see  now", new)).unwrap();
        assert_eq!(ranges(&drafted).len(), 1);
        assert!(drafted.contains("a.com") && !drafted.contains("https"));
        chips.titled("https://a.com/x", "A Very Long Page Title That Goes On And On");
        let renames = chips.retitled(&drafted);
        assert_eq!(renames.len(), 1);
        let mut named = drafted.clone();
        named.replace_range(renames[0].0.clone(), &renames[0].1);
        assert!(named.contains("A\u{a0}Very\u{a0}Long") && named.contains('…'));
        assert_eq!(chips.expand(&named), new);
        assert!(chips.retitled(&named).is_empty());
        // Typed against the chip, the text does not join the address.
        assert_eq!(chips.expand(&format!("{drafted}fix")), "see https://a.com/x now".to_owned() + "fix");
        let tag = chips.tag("https://a.com/x");
        assert_eq!(chips.expand(&format!("a{tag}b{tag}{tag}")), "a https://a.com/x b https://a.com/x https://a.com/x");
    }

    #[test]
    fn typing_after_a_link_and_links_in_code_stay_text() {
        let chips = LinkChips::default();
        assert_eq!(chips.collapse("https://a.com/x and", inserted("https://a.com/x an", "https://a.com/x and")), None);
        assert_eq!(chips.collapse("`https://a.com`", 0..15), None);
    }

    #[test]
    fn a_title_reads_each_link_as_its_chip() {
        assert_eq!(LinkChips::default().named("see https://www.a.com/x/y now"), "see a.com now");
    }

    #[test]
    fn two_links_that_read_the_same_keep_their_own_address() {
        let chips = LinkChips::default();
        let text = "https://a.com/1 https://a.com/2";
        let drafted = chips.collapse(text, 0..text.len()).unwrap();
        assert_eq!(chips.expand(&drafted), text);
    }
}
