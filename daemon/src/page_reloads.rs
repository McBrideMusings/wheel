//! When each page was last told to reload, kept so a client that missed it can tell. `pane_reload`
//! is one broadcast: a client that was suspended, disconnected or on another server never hears it,
//! and nothing is sent for a file changed while wheeld was down. So every reload moves its page's
//! mark, each `status` carries the marks, and a client loads again any page whose mark is not the
//! one it loaded at. The marks, and a digest of what each page last showed, outlive wheeld.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use wheel_proto::{PaneKind, ServerMsg};

use crate::server::AppState;

const FILE: &str = "page-reloads.json";

pub(crate) struct PageReloads {
    path: PathBuf,
    global: broadcast::Sender<ServerMsg>,
    held: Mutex<Held>,
}

#[derive(Default, Serialize, Deserialize)]
struct Held {
    /// Each page's mark: when it was last told to reload, in Unix milliseconds.
    marks: BTreeMap<String, u64>,
    /// A digest of each part of what a page showed: its artifact's folder, its data, its plugin's files.
    shown: BTreeMap<String, BTreeMap<String, String>>,
    /// What each file under `.wheel/` held.
    page_files: BTreeMap<String, String>,
}

/// When a page is told to reload for what it shows.
#[derive(Clone, Copy)]
enum Tell {
    Never,
    /// It showed something else before.
    IfChanged,
    Always,
}

impl PageReloads {
    pub(crate) fn load(instance_dir: &std::path::Path, global: broadcast::Sender<ServerMsg>) -> PageReloads {
        let path = instance_dir.join(FILE);
        let held = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                tracing::warn!(path = %path.display(), error = %e, "the saved page marks did not parse; a page changed while wheeld was down reloads after its next change");
                Held::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Held::default(),
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "could not read the saved page marks");
                Held::default()
            }
        };
        PageReloads { path, global, held: Mutex::new(held) }
    }

    /// `part` of `pane` shows `digest`: keep it, and tell `pane` and its `mirrors` to reload as `tell`
    /// says. True when they were told.
    fn note(&self, pane: &str, part: &str, digest: String, mirrors: &[String], tell: Tell) -> bool {
        let mut held = self.held.lock().unwrap();
        let before = held.shown.entry(pane.into()).or_default().insert(part.into(), digest.clone());
        let same = before.as_ref() == Some(&digest);
        let told = match tell {
            Tell::Never => false,
            Tell::IfChanged => before.is_some() && !same,
            Tell::Always => true,
        };
        if told {
            self.send(&mut held, &[(pane, mirrors)]);
        } else if !same {
            self.save(&held);
        }
        told
    }

    /// The files under `.wheel/` hold `now`: tell each of `pages` (its id, the names it links and its
    /// mirrors) that links one which held something else before. Returns those told and the file.
    pub(crate) fn page_files(&self, now: BTreeMap<String, String>, pages: &[(String, BTreeSet<String>, Vec<String>)]) -> Vec<(String, String)> {
        let mut held = self.held.lock().unwrap();
        if held.page_files == now {
            return Vec::new();
        }
        let before = std::mem::replace(&mut held.page_files, now);
        let differs = |name: &&String| !before.is_empty() && before.get(*name) != held.page_files.get(*name);
        let stale: Vec<_> = pages.iter().filter_map(|(pane, names, mirrors)| Some((pane, names.iter().find(differs)?, mirrors))).collect();
        let told = stale.iter().map(|(pane, file, _)| (pane.to_string(), file.to_string())).collect();
        let pages: Vec<(&str, &[String])> = stale.iter().map(|(pane, _, mirrors)| (pane.as_str(), mirrors.as_slice())).collect();
        self.send(&mut held, &pages);
        told
    }

    /// `pane` shows something else now, or is gone: what it showed is no longer compared. Its mark
    /// stays, for a client that has yet to hear of either.
    pub(crate) fn forget_shown(&self, pane: &str) {
        let mut held = self.held.lock().unwrap();
        if held.shown.remove(pane).is_some() {
            self.save(&held);
        }
    }

    /// Forget every page not in `ids`.
    pub(crate) fn keep(&self, ids: &HashSet<&str>) {
        let mut held = self.held.lock().unwrap();
        held.marks.retain(|id, _| ids.contains(id.as_str()));
        held.shown.retain(|id, _| ids.contains(id.as_str()));
        self.save(&held);
    }

    fn mark(&self, pane: &str) -> Option<u64> {
        self.held.lock().unwrap().marks.get(pane).copied()
    }

    /// Move the mark of each of `pages` and send it, for each of its mirrors and then the page: a client cut off between
    /// them takes a mirror it was not told of for as new as the page it was. Saved
    /// before it is sent, with whatever else `held` came to hold: no client has a mark a restarted
    /// wheeld does not know, and no digest is kept without the mark it moved.
    fn send(&self, held: &mut Held, pages: &[(&str, &[String])]) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        for (pane, _) in pages {
            let mark = held.marks.entry(pane.to_string()).or_default();
            *mark = now.max(*mark + 1);
        }
        self.save(held);
        for (pane, mirrors) in pages {
            let mark = held.marks[*pane];
            for pane in mirrors.iter().map(String::as_str).chain(std::iter::once(*pane)) {
                let _ = self.global.send(ServerMsg::PaneReload { pane: pane.into(), mark });
            }
        }
    }

    fn save(&self, held: &Held) {
        let saved = serde_json::to_vec(held).map_err(std::io::Error::other).and_then(|bytes| crate::private_file::write(&self.path, &bytes));
        if let Err(e) = saved {
            tracing::warn!(path = %self.path.display(), error = %e, "could not save the page marks; a reload missed across a restart is not caught up");
        }
    }
}

impl AppState {
    /// Tell every client to reload `pane` and its mirrors: those that hear it now, and those that
    /// come back later and read the marks. Every `pane_reload` is sent by [`PageReloads::send`].
    pub(crate) fn reload_page(&self, pane: &str) {
        let mirrors = self.mirrors_of(pane);
        let mut held = self.page_reloads.held.lock().unwrap();
        self.page_reloads.send(&mut held, &[(pane, &mirrors)]);
    }

    /// `part` of `pane` changed and shows `digest` now: reload it.
    pub(crate) fn page_changed(&self, pane: &str, part: &str, digest: String) {
        self.page_reloads.note(pane, part, digest, &self.mirrors_of(pane), Tell::Always);
    }

    /// `part` of `pane` shows `digest`, as this wheeld first reads it. A page that showed something
    /// else before changed while nothing watched it: reload it.
    pub(crate) fn page_shows(&self, pane: &str, part: &str, digest: String) {
        if self.page_reloads.note(pane, part, digest, &self.mirrors_of(pane), Tell::IfChanged) {
            tracing::info!(%pane, %part, "pane reload: it changed while nothing watched it");
        }
    }

    /// `part` of `pane` shows `digest`, and the page was already told to reload for it.
    pub(crate) fn page_told(&self, pane: &str, part: &str, digest: String) {
        self.page_reloads.note(pane, part, digest, &[], Tell::Never);
    }

    /// The mirrors of `pane`, which reload when it does.
    pub(crate) fn mirrors_of(&self, pane: &str) -> Vec<String> {
        self.panes_drawing().into_iter().filter(|(id, source)| source == pane && id != pane).map(|(id, _)| id).collect()
    }

    /// The mark of every page that is still there, as `status` carries them; a mirror has its source's.
    pub(crate) fn reload_marks(&self) -> BTreeMap<String, u64> {
        let mut pages = self.panes_drawing();
        let kept = |id: &String| (id.clone(), id.clone());
        pages.extend(self.card_pages.lock().unwrap().keys().map(kept));
        pages.extend(self.embed_pages.lock().unwrap().keys().map(kept));
        pages.into_iter().filter_map(|(id, source)| Some((id, self.page_reloads.mark(&source)?))).collect()
    }

    /// Each pane and the pane whose content it draws: itself, or a mirror's source.
    fn panes_drawing(&self) -> Vec<(String, String)> {
        let spaces = self.spaces.lock().unwrap();
        let panes = spaces.spaces.iter().flat_map(crate::spaces::space_panes);
        panes
            .map(|(id, kind)| match kind {
                PaneKind::Mirror { source, .. } => (id.to_string(), source.clone()),
                _ => (id.to_string(), id.to_string()),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_and_what_pages_showed_outlive_wheeld() {
        let dir = tempfile::tempdir().unwrap();
        let (global, mut events) = broadcast::channel(16);
        let run = || PageReloads::load(dir.path(), global.clone());

        let first = run();
        let mirrors = ["m1".to_string()];
        assert!(!first.note("p1", "artifact", "one".into(), &mirrors, Tell::IfChanged), "a page seen for the first time has not changed");
        assert_eq!(first.mark("p1"), None);
        first.note("p1", "artifact", "one".into(), &mirrors, Tell::Always);
        let mark = first.mark("p1").unwrap();
        for id in ["m1", "p1"] {
            assert!(matches!(events.try_recv().unwrap(), ServerMsg::PaneReload { pane, mark: m } if pane == id && m == mark));
        }
        first.note("p1", "artifact", "one".into(), &[], Tell::Always);
        assert!(first.mark("p1").unwrap() > mark, "two reloads in one millisecond have two marks");
        let pages = [("p1".to_string(), BTreeSet::from(["b.js".to_string()]), vec![])];
        assert!(first.page_files([("a.css".into(), "1".into())].into(), &pages).is_empty());
        let mark = first.mark("p1");

        let again = run();
        assert_eq!(again.mark("p1"), mark);
        assert!(!again.note("p1", "artifact", "one".into(), &[], Tell::IfChanged));
        assert!(again.note("p1", "artifact", "two".into(), &[], Tell::IfChanged));
        assert!(again.mark("p1") > mark);
        let mark = again.mark("p1");
        let now = [("a.css".into(), "1".into()), ("b.js".into(), "1".into())];
        assert_eq!(again.page_files(now.into(), &pages), [("p1".to_string(), "b.js".to_string())]);
        assert!(again.mark("p1") > mark);
        let mark = again.mark("p1");

        // A pane that came to show something else is compared with nothing, and keeps its mark.
        again.forget_shown("p1");
        assert!(!again.note("p1", "artifact", "three".into(), &[], Tell::IfChanged));
        assert_eq!(again.mark("p1"), mark);
        again.keep(&HashSet::from(["p2"]));
        assert_eq!(run().mark("p1"), None);
    }
}
