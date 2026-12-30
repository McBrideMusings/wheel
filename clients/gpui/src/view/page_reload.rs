//! `pane_reload`, and the ones this client could not act on: while another server is in the window or the connection is
//! down a page keeps its old files, and loads the new ones as soon as neither holds.

use wheel_gpui_core::daemon::Endpoint;

use super::{Client, Link};

impl Client {
    /// wheeld told `page` to reload and moved its mark to `mark`; 0 comes from a wheeld that keeps no marks.
    pub(super) fn told_to_reload(&mut self, page: &str, mark: u64) {
        if mark == 0 {
            if !self.parked {
                self.reload_shown(page);
            }
            return;
        }
        self.page_marks.told(page, mark);
        self.load_behind();
    }

    /// Load every page held that is older than its mark, when this client can.
    pub(super) fn load_behind(&mut self) {
        if self.parked || self.link != Link::Up {
            return;
        }
        let spaces = &self.spaces;
        for page in self.page_marks.take_behind(|p| spaces.shown_pane(p)?.mirror.as_ref().map(|m| m.source.clone())) {
            self.reload_shown(&page);
        }
    }

    /// Load what this window holds for `page` again: its page, in a pane, a card or a plugin's embed, its plugin script,
    /// its file tree and file (unsaved edits kept), or the settings. A view still to be made loads what is there then.
    fn reload_shown(&mut self, page: &str) {
        let leaf = self.spaces.shown_pane(page);
        let settings = leaf.is_some_and(|l| l.kind == "settings");
        let view = self.opened.contains_key(page) && !leaf.is_some_and(|l| self.native_view_waits(l)) || self.card_views.contains_key(page);
        let embeds = self.embeds_of_page(page);
        if !(settings || view || !embeds.is_empty() || self.plugins.contains_key(page) || self.files.has(page)) {
            return;
        }
        self.log(format!("pane {page}: reloading what this window shows"));
        for key in embeds {
            self.native.reload_embed(&key);
        }
        if view {
            self.native.reload(page);
        }
        self.reload_plugin(page);
        self.files_reload(page);
        if settings {
            self.ask_settings();
        }
    }

    /// A new connection, to `next`: close each page that did not arrive whole, in a pane, a card or a plugin's embed, and
    /// every pane's page when the address or token it fetches with is another. The next frame opens them again.
    pub(super) fn close_lost_views(&mut self, next: &Endpoint) {
        let status = self.native.status();
        let whole = |id: &str| status["panes"][id]["whole"].as_bool();
        let same = next.daemon() == self.endpoint.daemon();
        let lost: Vec<String> = self.opened.keys().filter(|id| !same || whole(id) != Some(true)).cloned().collect();
        for id in lost {
            self.native.close(&id);
            self.opened.remove(&id);
        }
        // A map or video embed has no page, so no `whole`.
        let lost: Vec<String> = self.card_views.keys().filter(|id| whole(id) == Some(false)).cloned().collect();
        for id in lost {
            self.native.close(&id);
            self.card_views.remove(&id);
        }
        let lost: Vec<String> = self.embed_slots.keys().filter(|key| whole(key) == Some(false)).cloned().collect();
        for key in lost {
            self.native.close_embed(&key);
            self.embed_slots.remove(&key);
        }
    }
}
