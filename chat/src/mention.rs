//! `@` in an agent's composer (ADR-0067): which words open the pane list, which panes it lists and
//! in what order, what a row lights up, and the message a picked pane becomes. Both apps call it;
//! each paints its own list and chips.
use crate::pane_chips::{NBSP, PaneChip, chip_tag, is_block_line};
use crate::pane_search::{self, Field, Subject};
use std::ops::Range;
use wheel_proto::pane_ref::{PaneRef, TAG};

/// The most panes ranked into the list.
pub const MOST: usize = 50;

const SPACES_PER_SERVER: u64 = 100_000;

/// `PaneEntry::order` across servers: the sidebar lists one server's spaces before the next's, so
/// `server` leads and `at`, the space's place in its own server's sidebar, follows. A space the
/// sidebar does not list goes last on its server.
#[uniffi::export]
pub fn mention_order(server: u64, at: u64) -> u64 {
    server * SPACES_PER_SERVER + at.min(SPACES_PER_SERVER - 1)
}

/// One pane the list can offer, on one server.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct PaneEntry {
    /// The client's own name for the server: the Mac's `local` or a paired id, the phone's `host.id`.
    pub server_key: String,
    pub server_id: String,
    pub server_name: String,
    pub space_id: String,
    pub space_name: String,
    /// The named group of spaces the pane's space is in (ADR-0021).
    pub session_name: String,
    /// Where the pane's space sits in the sidebar (`Subject::order`).
    pub order: u64,
    pub pane: String,
    pub name: String,
    pub kind: String,
    pub agent: Option<String>,
    pub program: String,
    pub folder: String,
}

impl PaneEntry {
    /// What names the pane to a program: its id, its agent's id, the program it runs.
    fn ids(&self) -> [&str; 3] {
        [&self.pane, self.agent.as_deref().unwrap_or(""), &self.program]
    }

    fn subject<'a>(&'a self, ids: &'a [&'a str], here: bool) -> Subject<'a> {
        Subject { pane_name: &self.name, space_name: &self.space_name, session_name: &self.session_name, machine: &self.server_name, folder: &self.folder, ids, here, order: self.order as usize, active_ms: 0 }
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
pub fn rank(query: &str, all: &[&PaneEntry], here: (&str, &str)) -> Vec<usize> {
    let query = query.trim();
    let local = |c: &PaneEntry| c.server_key == here.0 && c.space_id == here.1;
    if query.is_empty() {
        let mut kept: Vec<usize> = (0..all.len()).filter(|&i| local(all[i])).collect();
        kept.sort_by_key(|&i| (all[i].agent.is_none(), i));
        return kept;
    }
    let ids: Vec<[&str; 3]> = all.iter().map(|c| c.ids()).collect();
    let subjects: Vec<Subject> = all.iter().zip(&ids).map(|(c, ids)| c.subject(ids, local(c))).collect();
    pane_search::rank(&subjects, query).into_iter().map(|h| h.index).collect()
}

/// The dim line under a row whose words matched only the pane's folder or one of its ids: the
/// text that matched. None when the name, space, session or machine matched, which the row shows.
pub fn dim_line(c: &PaneEntry, query: &str) -> Option<String> {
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

/// `draft` with the mention at its end (`@` and what follows) replaced by `tag` and a space.
pub fn accepted(draft: &str, tag: &str) -> String {
    let rest = query(draft).map_or(0, |q| q.len() + 1);
    format!("{}{tag} ", &draft[..draft.len() - rest])
}

/// A run of a row's words, `hit` when it is inside one of the typed words.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Run {
    pub text: String,
    pub hit: bool,
}

/// One row of the list: the pane at `index` of the panes given, and the words it draws.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct MentionRow {
    pub index: u32,
    pub name: Vec<Run>,
    /// `space - session`.
    pub place: Vec<Run>,
    pub dim: Option<String>,
}

fn runs(text: &str, query: &str) -> Vec<Run> {
    marked(text, query).into_iter().map(|(text, hit)| Run { text, hit }).collect()
}

/// The words the row for `c`, the pane at `index`, draws under `query`.
pub fn row(index: u32, c: &PaneEntry, query: &str) -> MentionRow {
    let mut place = vec![];
    for (n, part) in [c.space_name.as_str(), c.session_name.as_str()].into_iter().filter(|p| !p.is_empty()).enumerate() {
        if n > 0 {
            place.push(Run { text: " - ".into(), hit: false });
        }
        place.extend(runs(part, query));
    }
    MentionRow { index, name: runs(&c.name, query), place, dim: dim_line(c, query) }
}

/// The list `draft` opens for an agent in `here_space` on `here_server`, best first (empty for "No
/// match"); None while the draft ends in no `@` words.
#[uniffi::export]
pub fn mention_list(draft: String, panes: Vec<PaneEntry>, here_server: String, here_space: String) -> Option<Vec<MentionRow>> {
    let query = query(&draft)?;
    let all: Vec<&PaneEntry> = panes.iter().collect();
    Some(rank(query, &all, (&here_server, &here_space)).into_iter().take(MOST).map(|i| row(i as u32, all[i], query)).collect())
}

/// Whether `draft` ends in `@` words, so a client need not gather its panes while it does not.
#[uniffi::export]
pub fn mention_typed(draft: String) -> bool {
    query(&draft).is_some()
}

#[uniffi::export]
pub fn mention_accepted(draft: String, tag: String) -> String {
    accepted(&draft, &tag)
}

/// The tag that stands for `chip` in a draft that draws it as is (the phone). `taken` are the chips
/// made so far: two servers sharing a name keep their tags apart.
#[uniffi::export]
pub fn mention_tag(chip: PaneChip, taken: Vec<DraftChip>) -> String {
    let mut tag = chip_tag(&chip.clone().into());
    while taken.iter().any(|t| t.tag == tag && (&t.chip.server_id, &t.chip.pane) != (&chip.server_id, &chip.pane)) {
        tag.insert(tag.len() - 1, '\u{2062}');
    }
    tag
}

/// The reference block the agent gets for a pane of `kind`.
#[uniffi::export]
pub fn pane_block(chip: PaneChip, kind: String) -> String {
    PaneRef::from(chip).block(&kind)
}

/// The message the agent receives: each chip (the bytes of `draft` it covers, its pane and block) as
/// its short tag with plain spaces, then each distinct pane's block once, in the order the panes
/// first appear. `chips` is in the draft's order.
pub fn assemble(draft: &str, chips: impl IntoIterator<Item = (Range<usize>, PaneRef, String)>) -> String {
    let mut text = String::new();
    let mut blocks: Vec<String> = vec![];
    let mut seen: Vec<String> = vec![];
    let mut at = 0;
    for (range, r, block) in chips {
        let sent = chip_tag(&r).replace(NBSP, " ");
        text.push_str(&draft[at..range.start]);
        text.push_str(&sent);
        at = range.end;
        if !seen.contains(&sent) {
            seen.push(sent);
            blocks.push(block);
        }
    }
    text.push_str(&draft[at..]);
    if blocks.is_empty() {
        return text;
    }
    format!("{}\n\n{}", text.trim_end(), blocks.join("\n\n"))
}

/// A chip a draft holds: the tag it reads as, its pane and the block it sends.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct DraftChip {
    pub tag: String,
    pub chip: PaneChip,
    pub block: String,
}

/// `draft` as it is sent, where each of `chips` it holds stands for its pane (`assemble`).
#[uniffi::export]
pub fn mention_expanded(draft: String, chips: Vec<DraftChip>) -> String {
    let mut found: Vec<(Range<usize>, PaneRef, String)> = chips.into_iter()
        .flat_map(|c| draft.match_indices(&c.tag).map(|(at, tag)| (at..at + tag.len(), c.chip.clone().into(), c.block.clone())).collect::<Vec<_>>())
        .collect();
    found.sort_by_key(|(range, ..)| range.start);
    assemble(&draft, found)
}

/// `text` with each pasted reference block (the `wheel-pane:` line and the command lines after it) as
/// its chip: over each `[pane <server>/<pane>]` the text names it by, as a copied chip does, else in
/// the block's place. `tag` remembers a pane and its block and returns what stands for it in a draft.
/// None when it holds no block.
pub fn collapse(text: &str, mut tag: impl FnMut(&PaneRef, String) -> String) -> Option<String> {
    if !text.contains(TAG) {
        return None;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<String> = vec![];
    // Each block: the line it began on, and its pane and words.
    let mut blocks = vec![];
    let mut i = 0;
    while i < lines.len() {
        // The block's tag line may follow text on the same line (a paste after "see ").
        let at = lines[i].find(TAG).filter(|&at| lines[i][..at].is_empty() || lines[i][..at].ends_with(char::is_whitespace));
        let found = at.and_then(|at| PaneRef::parse_tag(&lines[i][at..]).map(|r| (r, lines[i][..at].to_owned())));
        if let Some((r, before)) = found {
            let mut j = i + 1;
            while j < lines.len() && is_block_line(lines[j].trim_start()) {
                j += 1;
            }
            let first = &lines[i][before.len()..];
            let block = std::iter::once(first).chain(lines[i + 1..j].iter().copied()).map(str::trim).collect::<Vec<_>>().join("\n");
            blocks.push((out.len(), r, block));
            out.push(before);
            i = j;
        } else {
            out.push(lines[i].to_owned());
            i += 1;
        }
    }
    let mut emptied = vec![];
    for (line, r, block) in &blocks {
        let chip = tag(r, block.clone());
        let sent = chip_tag(r).replace(NBSP, " ");
        if out.iter().any(|l| l.contains(&sent) || l.contains(&chip)) {
            out.iter_mut().for_each(|l| *l = l.replace(&sent, &chip));
            if out[*line].is_empty() {
                emptied.push(*line);
            }
        } else {
            // The chip takes the block's place in its line, and a space after it.
            out[*line] = format!("{}{chip} ", out[*line]);
        }
    }
    for line in emptied.into_iter().rev() {
        out.remove(line);
        // The blank line that set the block off from the message goes with it.
        if line > 0 && out[line - 1].is_empty() {
            out.remove(line - 1);
        }
    }
    (!blocks.is_empty()).then(|| out.join("\n"))
}

/// A draft whose reference blocks became chips, and the chips it now names.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Collapsed {
    pub draft: String,
    pub chips: Vec<DraftChip>,
}

/// `collapse` for a draft that draws each chip's tag as is; `taken` are the chips made so far.
#[uniffi::export]
pub fn mention_collapsed(draft: String, taken: Vec<DraftChip>) -> Option<Collapsed> {
    let mut chips: Vec<DraftChip> = vec![];
    let draft = collapse(&draft, |r, block| {
        let chip = PaneChip::from(r.clone());
        let tag = mention_tag(chip.clone(), taken.iter().chain(&chips).cloned().collect());
        chips.push(DraftChip { tag: tag.clone(), chip, block });
        tag
    })?;
    Some(Collapsed { draft, chips })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(server: &str, space: &str, id: &str, name: &str, agent: Option<&str>) -> PaneEntry {
        PaneEntry { server_key: server.into(), server_id: format!("{server}-id"), server_name: server.into(), space_id: space.into(), space_name: space.into(), pane: id.into(), name: name.into(), agent: agent.map(Into::into), kind: if agent.is_some() { "agent" } else { "terminal" }.into(), ..Default::default() }
    }

    #[test]
    fn a_bare_at_lists_this_space_and_words_reach_every_server() {
        let panes = vec![pane("mac", "s1", "p1", "logs", None), pane("mac", "s1", "p2", "fixer", Some("w1")), pane("dev", "s9", "p3", "build logs", None)];
        let listed = |draft: &str| mention_list(draft.into(), panes.clone(), "mac".into(), "s1".into()).map(|r| r.iter().map(|r| r.index).collect::<Vec<_>>());
        assert_eq!(listed("see @"), Some(vec![1, 0]));
        assert_eq!(listed("see @logs"), Some(vec![0, 2]));
        assert_eq!(listed("see @zzz"), Some(vec![]));
        assert_eq!(listed("a@b.com"), None);
    }

    #[test]
    fn a_server_leads_the_order_and_an_unlisted_space_goes_last_on_it() {
        assert!(mention_order(0, u64::MAX) < mention_order(1, 0));
        assert!(mention_order(1, 3) < mention_order(1, u64::MAX));
    }

    #[test]
    fn a_picked_pane_is_sent_as_its_tag_and_block_and_comes_back_as_its_tag() {
        let entry = pane("dev", "s9", "p3", "build logs", None);
        let r = entry.reference();
        let chip = PaneChip::from(r.clone());
        let tag = mention_tag(chip.clone(), vec![]);
        let block = pane_block(chip.clone(), "terminal".into());
        let draft = mention_accepted("tail @build".into(), tag.clone());
        assert_eq!(draft, format!("tail {tag} "));
        let sent = mention_expanded(draft, vec![DraftChip { tag: tag.clone(), chip, block: block.clone() }]);
        assert_eq!(sent, format!("tail [pane dev/p3]\n\n{block}"));
        let back = mention_collapsed(sent, vec![]).unwrap();
        assert_eq!((back.draft.trim_end(), back.chips.len()), (format!("tail {tag}").as_str(), 1));
        assert_eq!(back.chips[0].block, block);
        assert_eq!(mention_collapsed("tail [pane dev/p3]".into(), vec![]), None);
    }
}
