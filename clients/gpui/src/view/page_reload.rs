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
        for page in self.page_marks.take_behind() {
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

    /// A new connection, to `next`: close each page that did not load whole, and every page when the address or token it
    /// fetches with is another. The next frame opens them again.
    pub(super) fn close_lost_views(&mut self, next: &Endpoint) {
        let status = self.native.status();
        let same = next.daemon() == self.endpoint.daemon();
        let lost: Vec<String> = self.opened.keys().filter(|id| !same || !loaded_whole(&status["panes"][id.as_str()])).cloned().collect();
        for id in lost {
            self.native.close(&id);
            self.opened.remove(&id);
        }
    }
}

/// Whether a page's entry in the pane host's status has loaded, with no load failed, refused or still running.
fn loaded_whole(page: &serde_json::Value) -> bool {
    page["loads"].as_array().is_some_and(|l| !l.is_empty()) && page["failures"] == 0 && page["loading"] != true && page["status"].as_u64().is_none_or(|s| s < 400)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn only_a_page_that_loaded_whole_outlives_its_connection() {
        let page = |change: serde_json::Value| {
            let mut page = json!({"loads": ["v1"], "failures": 0, "status": 200});
            page.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
            super::loaded_whole(&page)
        };
        assert!(page(json!({})));
        assert!(page(json!({"loading": false, "status": null})));
        assert!(!page(json!({"loads": []})), "cut off before it loaded");
        assert!(!page(json!({"failures": 1})), "a later load failed");
        assert!(!page(json!({"loading": true})));
        assert!(!page(json!({"status": 502})), "the page shows a refusal");
        assert!(!super::loaded_whole(&serde_json::Value::Null));
    }
}
