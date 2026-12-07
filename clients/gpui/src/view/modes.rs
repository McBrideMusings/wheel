//! The modes a window offers: the built-in ones (`header::MODES`), then the shown space's plugin
//! views (`[[view]]`, ADR-0064), each a mode whose id is `<plugin>/<view>`. Every space's views are
//! kept as wheeld lists them, in `status` and `views_changed`.
use super::*;
use wheel_proto::ViewInfo;

impl Client {
    /// The modes the menu and the palette list now, as (id, title, icon), in order.
    pub fn modes_offered(&self) -> Vec<(String, String, String)> {
        let builtin = header::MODES.iter().map(|(id, title, icon)| ((*id).to_owned(), (*title).to_owned(), (*icon).to_owned()));
        builtin.chain(self.space_views().iter().map(|v| (view_mode(v), v.title.clone(), v.icon.clone()))).collect()
    }

    pub fn mode_offered(&self, id: &str) -> bool {
        header::MODES.iter().any(|m| m.0 == id) || self.view_of(id).is_some()
    }

    /// The shown space's views, as wheeld listed them; none before it has.
    fn space_views(&self) -> &[ViewInfo] {
        self.space_id.as_ref().and_then(|s| self.views.get(s)).map_or(&[], Vec::as_slice)
    }

    /// The shown space's view whose mode id is `mode`.
    fn view_of(&self, mode: &str) -> Option<&ViewInfo> {
        self.space_views().iter().find(|v| view_mode(v) == mode)
    }

    /// The view the window's body draws, when its mode is one.
    pub fn shown_view(&self) -> Option<&ViewInfo> {
        self.view_of(&self.win.mode)
    }

    /// The views a `status` reply carries, by space id.
    pub(super) fn take_status_views(&mut self, views: &std::collections::BTreeMap<String, Vec<ViewInfo>>) {
        self.views = views.clone().into_iter().collect();
        self.rebuild_keymap();
    }

    /// `views_changed`. Returns whether it was one.
    pub(super) fn on_views_message(&mut self, message: &ServerMsg) -> bool {
        let ServerMsg::ViewsChanged { space, views } = message else { return false };
        if self.views.get(space) != Some(views) {
            let listed: Vec<String> = views.iter().map(|v| format!("{}.{}", v.plugin, v.id)).collect();
            self.log(format!("views for {space}: {}", if listed.is_empty() { "none".to_owned() } else { listed.join(", ") }));
            self.views.insert(space.clone(), views.clone());
            // Each view is an action the `keybind` setting can bind.
            self.rebuild_keymap();
        }
        true
    }

    /// Each frame: a window whose mode is not offered shows Spaces: a restored window's saved mode
    /// this client lacks, or a view the shown space does not list. Until wheeld has listed the
    /// shown space's views, a view's mode waits for the list.
    pub(super) fn sync_mode(&mut self) {
        let listed = self.space_id.as_ref().is_some_and(|s| self.views.contains_key(s));
        if listed && !self.mode_offered(&self.win.mode.clone()) {
            self.log(format!("mode {}: not offered; showing spaces", self.win.mode));
            self.set_mode("spaces");
        }
    }

    /// Each frame: the shown view's script runs and a view no longer shown ends its own.
    /// Returns the shown view's address.
    pub(super) fn sync_view_host(&mut self) -> Option<String> {
        let shown = self.shown_view().map(|v| v.address.clone());
        let stale: Vec<String> = self.plugins.keys().filter(|k| k.starts_with("view:") && Some(*k) != shown.as_ref()).cloned().collect();
        for address in stale {
            self.end_plugin(&address);
        }
        shown.filter(|a| self.host_plugin(a))
    }

    /// Each frame: this connection reads the badge feed of every view the shown space offers, and
    /// lets go of those no view names any more.
    pub(super) fn sync_view_badges(&mut self) {
        if self.link != Link::Up {
            return;
        }
        let wanted: HashMap<String, String> = self.space_views().iter().filter_map(|v| Some((v.address.clone(), v.badge.clone()?))).collect();
        let gone: Vec<(String, String)> = self.view_badges.iter().filter(|(a, (f, _))| wanted.get(*a) != Some(f)).map(|(a, (f, _))| (a.clone(), f.clone())).collect();
        for (address, feed) in gone {
            self.view_badges.remove(&address);
            self.release_feed(&address, feed, serde_json::json!({}));
        }
        for (address, feed) in wanted {
            if self.view_badges.contains_key(&address) {
                continue;
            }
            self.log(format!("view badge {address}: reads {feed}"));
            self.view_badges.insert(address.clone(), (feed.clone(), None));
            let req = self.req();
            self.send(&ClientMsg::FeedSubscribe { req: Some(req), pane: address, feed, params: serde_json::json!({}) });
        }
    }

    /// Records a `feed_update` for a view's badge. Returns whether it was one.
    pub(super) fn on_badge_update(&mut self, message: &ServerMsg) -> bool {
        let ServerMsg::FeedUpdate { pane, feed, params, value, .. } = message else { return false };
        let Some((_, last)) = self.view_badges.get_mut(pane).filter(|(f, _)| f == feed && badge_params(params)) else { return false };
        last.clone_from(value);
        true
    }

    /// Whether this connection reads `feed` with `params` for view `address`'s badge.
    pub(super) fn reads_badge(&self, address: &str, feed: &str, params: &serde_json::Value) -> bool {
        badge_params(params) && self.view_badges.get(address).is_some_and(|(f, _)| f == feed)
    }

    /// The badge view `address` shows now.
    fn view_badge(&self, address: &str) -> header::Badge {
        self.view_badges.get(address).and_then(|(_, v)| v.as_ref()).map(header::Badge::of).unwrap_or_default()
    }

    /// Every mode the window offers but Spaces, as a view button with its badge. Agents, drawn
    /// natively, takes its badge from the session's panes as `wheel.needs_you` counts them.
    pub fn view_buttons(&self) -> Vec<header::ViewButton> {
        let needs = self.session_spaces().iter().flat_map(|s| s.shown()).filter(|l| matches!(l.status, Some(PaneStatus::NeedsYou { .. }))).count() as u64;
        self.modes_offered().into_iter().filter(|(id, _, _)| id != "spaces").map(|(mode, title, icon)| {
            let badge = match self.view_of(&mode) {
                Some(v) => self.view_badge(&v.address),
                None if mode == "agents" => header::Badge { dot: needs > 0, count: (needs > 0).then_some(needs), tint: None },
                None => header::Badge::default(),
            };
            header::ViewButton { mode, title, icon, badge }
        }).collect()
    }

    /// The pins the row draws now, in pin order.
    pub fn pinned_modes(&self) -> Vec<String> {
        let offered: Vec<String> = self.modes_offered().into_iter().map(|(id, _, _)| id).collect();
        self.view_pins.borrow().shown(&offered).cloned().collect()
    }

    pub fn view_pins(&self) -> crate::view_pins::Pins {
        (*self.view_pins.borrow()).clone()
    }

    /// Moves view `mode` to place `index` of the pins (`pinned`), or to More.
    pub fn move_view_pin(&mut self, mode: &str, pinned: bool, index: usize) {
        let pins = self.view_pins().moved(mode, pinned, index);
        self.set_view_pins(pins);
    }

    pub fn set_view_pins(&mut self, pins: crate::view_pins::Pins) {
        self.log(format!("view pins: {} (count {})", pins.modes.join(", "), pins.count));
        self.view_pins.borrow_mut().update(|p| *p = crate::view_pins::Pins { count: pins.count.min(crate::view_pins::MAX), ..pins });
    }

    /// The window's modes as `/state` `modes` carries them, with the shown space's views.
    pub fn modes_json(&self) -> serde_json::Value {
        let shown = self.shown_view().map(|v| serde_json::json!({
            "address": v.address,
            "error": self.plugins.get(&v.address).and_then(|h| h.pane.error()),
        }));
        serde_json::json!({
            "mode": self.win.mode,
            "offered": self.modes_offered().iter().map(|(id, title, icon)| serde_json::json!({"id": id, "title": title, "icon": icon})).collect::<Vec<_>>(),
            "views": self.space_views(),
            "shown_view": shown,
            "pins": self.view_pins().json(),
            "pinned": self.pinned_modes(),
            "badges": self.view_buttons().iter().map(|b| (b.mode.clone(), serde_json::json!({"dot": b.badge.dot, "count": b.badge.count, "tint": b.badge.tint}))).collect::<serde_json::Map<_, _>>(),
        })
    }
}

/// A badge reads its feed with no params; a script's read with other params is the script's alone.
fn badge_params(params: &serde_json::Value) -> bool {
    wheel_luau::same_params(params, &serde_json::Value::Null)
}

/// The window mode that shows `view`: `<plugin>/<view>`, which no built-in mode's id can be.
pub fn view_mode(view: &ViewInfo) -> String {
    format!("{}/{}", view.plugin, view.id)
}
