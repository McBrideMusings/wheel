//! Which panes make sound where nobody sees them: what the speaker beside a pane or a space draws
//! from. Each window has its own view of a pane, so what sounds and what shows is kept per window
//! and server, and a pane is marked while some window's view of it sounds and that window does not
//! show it. One registry serves the app, on the main thread.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};

/// One window's client of one server.
#[derive(Default)]
struct Views {
    /// The native views that sound, by slot key.
    sounding: BTreeSet<String>,
    /// The panes on screen.
    shown: BTreeSet<String>,
}

#[derive(Default)]
struct Registry {
    /// By (window, server).
    views: BTreeMap<(String, String), Views>,
}

/// The pane a native view belongs to: an embed's slot key is `<pane>#<node>`, and an agent pane's
/// footer has an address of its own.
pub fn pane_of(key: &str) -> &str {
    let host = crate::stream_pads::pane_of(key);
    wheel_proto::parse_footer_address(host).map_or(host, |(pane, ..)| pane)
}

impl Registry {
    fn unseen(&self) -> BTreeSet<(&str, &str)> {
        self.views
            .iter()
            .flat_map(|((_, server), v)| v.sounding.iter().map(|k| pane_of(k)).filter(|p| !v.shown.contains(*p)).map(move |p| (server.as_str(), p)))
            .collect()
    }
    /// Change `window`'s views of `server`; true when that changed what is marked.
    fn change(&mut self, window: &str, server: &str, f: impl FnOnce(&mut Views)) -> bool {
        let owned = |r: &Self| r.unseen().into_iter().map(|(s, p)| (s.to_owned(), p.to_owned())).collect::<BTreeSet<_>>();
        let before = owned(self);
        f(self.views.entry((window.to_owned(), server.to_owned())).or_default());
        before != owned(self)
    }
}

thread_local! {
    static REGISTRY: RefCell<Registry> = RefCell::default();
}

/// The native view `key` of `window`'s client of `server` started or stopped sounding; true when
/// that changed what is marked.
pub fn heard(window: &str, server: &str, key: &str, playing: bool) -> bool {
    REGISTRY.with_borrow_mut(|r| {
        r.change(window, server, |v| {
            if playing {
                v.sounding.insert(key.to_owned());
            } else {
                v.sounding.remove(key);
            }
        })
    })
}

/// The panes of `server` that `window` shows now; true when that changed what is marked.
pub fn shown(window: &str, server: &str, panes: BTreeSet<String>) -> bool {
    REGISTRY.with_borrow_mut(|r| {
        if r.views.get(&(window.to_owned(), server.to_owned())).is_some_and(|v| v.shown == panes) {
            return false;
        }
        r.change(window, server, |v| v.shown = panes)
    })
}

/// `window`'s client of `server` is gone, and its views with it; true when that changed what is marked.
pub fn forget(window: &str, server: &str) -> bool {
    REGISTRY.with_borrow_mut(|r| {
        let marked = r.change(window, server, |v| v.sounding.clear());
        r.views.remove(&(window.to_owned(), server.to_owned()));
        marked
    })
}

/// Whether one of `server`'s `panes` sounds where it is not shown.
pub fn any<'a>(server: &str, panes: impl IntoIterator<Item = &'a str>) -> bool {
    REGISTRY.with_borrow(|r| {
        let unseen = r.unseen();
        !unseen.is_empty() && panes.into_iter().any(|p| unseen.contains(&(server, p)))
    })
}

/// Every marked pane, as (server, pane).
pub fn unseen() -> Vec<(String, String)> {
    REGISTRY.with_borrow(|r| r.unseen().into_iter().map(|(s, p)| (s.to_owned(), p.to_owned())).collect())
}

/// The slot keys of `window`'s views of `server` that sound, shown or not.
pub fn sounding(window: &str, server: &str) -> Vec<String> {
    REGISTRY.with_borrow(|r| r.views.get(&(window.to_owned(), server.to_owned())).map(|v| v.sounding.iter().cloned().collect()).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(panes: &[&str]) -> BTreeSet<String> {
        panes.iter().map(|p| (*p).to_owned()).collect()
    }

    /// Each test runs on its own thread, so each has its own registry.
    #[test]
    fn a_pane_is_marked_only_while_it_sounds_off_screen() {
        assert!(!shown("w", "local", set(&["p1"])));
        assert!(!heard("w", "local", "p1", true), "it is on screen");
        assert!(!any("local", ["p1"]));
        assert!(shown("w", "local", set(&["p2"])), "it left the screen");
        assert!(any("local", ["p9", "p1"]));
        assert!(!any("dev", ["p1"]), "another server's pane of the same id");
        assert!(heard("w", "local", "p1", false));
        assert!(!any("local", ["p1"]));
    }

    #[test]
    fn an_embed_and_a_footer_count_for_their_pane() {
        assert!(heard("w", "dev", "p4#n7", true));
        assert!(!heard("w", "dev", "p4#n8", true), "the pane is marked already");
        assert!(any("dev", ["p4"]));
        assert!(!heard("w", "dev", "p4#n7", false), "its other embed still sounds");
        assert!(heard("w", "dev", "p4#n8", false));
        assert!(heard("w", "dev", "footer:p5/usage/footer#n1", true));
        assert!(any("dev", ["p5"]));
    }

    #[test]
    fn each_window_answers_for_its_own_view() {
        shown("a", "local", set(&["p1"]));
        assert!(heard("b", "local", "p1", true), "the view that sounds is window b's, which does not show it");
        assert!(any("local", ["p1"]));
        assert!(forget("b", "local"));
        assert!(unseen().is_empty());
        assert!(!forget("b", "local"));
    }
}
