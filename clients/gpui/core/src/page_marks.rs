//! The reload marks of a wheeld's pages, and which of them this client has yet to act on. wheeld moves a page's mark
//! each time it tells the page to reload and lists every mark in `status`, so a reload sent while the client could not
//! act (parked, disconnected, wheeld restarting) is found by comparing. Views opened later load what is there now, so
//! one record per page covers every view of it: each held view was loaded at the mark acted on, or after it.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct PageMarks {
    known: BTreeMap<String, u64>,
    acted: BTreeMap<String, u64>,
    /// The pages told by name since `take_behind`.
    told: BTreeSet<String>,
}

impl PageMarks {
    /// `pane_reload` told `page` to reload and moved its mark to `mark`.
    pub fn told(&mut self, page: &str, mark: u64) {
        self.known.insert(page.to_owned(), mark);
        self.told.insert(page.to_owned());
    }

    /// `status` listed every mark. One that lists none comes from a wheeld that keeps none, or that told no page to reload.
    pub fn listed(&mut self, marks: &BTreeMap<String, u64>) {
        self.known.extend(marks.iter().map(|(page, mark)| (page.clone(), *mark)));
    }

    /// The pages whose mark moved since this was last called: a view held of one is older than its files. `source` names
    /// the pane a mirror shows. wheeld gives a mirror its source's mark, and one made since the source was acted on and
    /// never told itself loaded what was there then.
    pub fn take_behind(&mut self, source: impl Fn(&str) -> Option<String>) -> Vec<String> {
        let acted = |page: &str| self.acted.get(page).or_else(|| if self.told.contains(page) { None } else { self.acted.get(&source(page)?) });
        let behind = self.known.iter().filter(|(page, mark)| acted(page) != Some(mark)).map(|(page, _)| page.clone()).collect();
        self.acted.clone_from(&self.known);
        self.told.clear();
        behind
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(list: &[(&str, u64)]) -> BTreeMap<String, u64> {
        list.iter().map(|(page, mark)| ((*page).to_owned(), *mark)).collect()
    }

    #[test]
    fn a_page_is_behind_once_for_each_mark_it_missed() {
        let mut m = PageMarks::default();
        m.listed(&marks(&[("p1", 5)]));
        assert_eq!(m.take_behind(|_| None), ["p1"], "the first list: the caller holds no view yet, or one older than it");
        m.listed(&marks(&[("p1", 5)]));
        assert!(m.take_behind(|_| None).is_empty(), "nothing moved");

        // Told live, then listed again on the next connection.
        m.told("p1", 6);
        assert_eq!(m.take_behind(|_| None), ["p1"]);
        m.listed(&marks(&[("p1", 6)]));
        assert!(m.take_behind(|_| None).is_empty());

        // Two reloads while nothing could act are one load, and a page first told then is behind too.
        m.told("p1", 7);
        m.told("p1", 8);
        m.told("p2", 8);
        assert_eq!(m.take_behind(|_| None), ["p1", "p2"]);
        assert!(m.take_behind(|_| None).is_empty());

        // A wheeld that keeps no marks lists none.
        m.listed(&marks(&[]));
        assert!(m.take_behind(|_| None).is_empty());
    }

    #[test]
    fn a_mirror_made_after_its_sources_reload_is_behind_only_when_the_source_is() {
        let mirror = |page: &str| (page == "m1").then(|| "p1".to_owned());
        let mut m = PageMarks::default();
        m.told("p1", 5);
        assert_eq!(m.take_behind(mirror), ["p1"]);
        m.listed(&marks(&[("p1", 5), ("m1", 5)]));
        assert!(m.take_behind(mirror).is_empty(), "the mirror was made after the reload");

        let mut m = PageMarks::default();
        m.told("p1", 5);
        m.take_behind(mirror);
        m.listed(&marks(&[("p1", 6), ("m1", 6)]));
        assert_eq!(m.take_behind(mirror), ["m1", "p1"], "both missed one");
    }

    #[test]
    fn a_mirror_told_after_its_source_is_behind_too() {
        let mirror = |page: &str| (page == "m1").then(|| "p1".to_owned());
        for listed in [marks(&[]), marks(&[("p1", 5)])] {
            let mut m = PageMarks::default();
            m.listed(&listed);
            m.take_behind(mirror);
            // The mirror is made here, and no `status` has listed it.
            m.told("p1", 6);
            assert_eq!(m.take_behind(mirror), ["p1"]);
            m.told("m1", 6);
            assert_eq!(m.take_behind(mirror), ["m1"], "it was open when its source reloaded");
            m.listed(&marks(&[("p1", 6), ("m1", 6)]));
            assert!(m.take_behind(mirror).is_empty());
        }
    }
}
