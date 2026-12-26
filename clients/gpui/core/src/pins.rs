//! Which window holds the page of each pinned pane (`pane_pin`). Only one window loads a pinned
//! page with no window showing it. A window that shows the pane makes its own view, as for any pane.
use std::collections::{BTreeMap, BTreeSet};

/// By window, the pinned panes it holds a page for, each as (server, pane).
#[derive(Default)]
pub struct Holders(BTreeMap<String, BTreeSet<(String, String)>>);

impl Holders {
    /// Whether `window` may load `pane`'s page unseen: no other window holds one.
    pub fn may_load(&self, window: &str, server: &str, pane: &str) -> bool {
        let key = (server.to_owned(), pane.to_owned());
        !self.0.iter().any(|(holder, panes)| holder != window && panes.contains(&key))
    }
    /// The pinned panes of `server` that `window` holds now, in place of what it held there.
    pub fn hold<'a>(&mut self, window: &str, server: &str, panes: impl Iterator<Item = &'a str>) {
        let held = self.0.entry(window.to_owned()).or_default();
        held.retain(|(s, _)| s != server);
        held.extend(panes.map(|p| (server.to_owned(), p.to_owned())));
    }
    /// The window's client for `server` closed, and its pages with it.
    pub fn forget(&mut self, window: &str, server: &str) {
        if let Some(held) = self.0.get_mut(window) {
            held.retain(|(s, _)| s != server);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pinned_page_loads_in_one_window_and_passes_on_when_it_closes() {
        let mut h = Holders::default();
        assert!(h.may_load("a", "s", "p1"));
        h.hold("a", "s", ["p1"].into_iter());
        assert!(h.may_load("a", "s", "p1") && !h.may_load("b", "s", "p1"));
        assert!(h.may_load("b", "other", "p1"), "another server's p1 is another pane");
        h.forget("a", "s");
        assert!(h.may_load("b", "s", "p1"));
    }
}
