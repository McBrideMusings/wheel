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
        self.view_of(&self.mode)
    }

    /// The views a `status` reply carries, by space id.
    pub(super) fn take_status_views(&mut self, views: &std::collections::BTreeMap<String, Vec<ViewInfo>>) {
        self.views = views.clone().into_iter().collect();
    }

    /// `views_changed`. Returns whether it was one.
    pub(super) fn on_views_message(&mut self, message: &ServerMsg) -> bool {
        let ServerMsg::ViewsChanged { space, views } = message else { return false };
        if self.views.get(space) != Some(views) {
            let listed: Vec<String> = views.iter().map(|v| format!("{}.{}", v.plugin, v.id)).collect();
            self.log(format!("views for {space}: {}", if listed.is_empty() { "none".to_owned() } else { listed.join(", ") }));
            self.views.insert(space.clone(), views.clone());
        }
        true
    }

    /// Each frame: a window whose mode is not offered shows Spaces: a restored window's saved mode
    /// this client lacks, or a view the shown space does not list. Until wheeld has listed the
    /// shown space's views, a view's mode waits for the list.
    pub(super) fn sync_mode(&mut self) {
        let listed = self.space_id.as_ref().is_some_and(|s| self.views.contains_key(s));
        if listed && !self.mode_offered(&self.mode.clone()) {
            self.log(format!("mode {}: not offered; showing spaces", self.mode));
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

    /// The window's modes as `/state` `modes` carries them, with the shown space's views.
    pub fn modes_json(&self) -> serde_json::Value {
        let shown = self.shown_view().map(|v| serde_json::json!({
            "address": v.address,
            "error": self.plugins.get(&v.address).and_then(|h| h.pane.error()),
        }));
        serde_json::json!({
            "mode": self.mode,
            "offered": self.modes_offered().iter().map(|(id, title, icon)| serde_json::json!({"id": id, "title": title, "icon": icon})).collect::<Vec<_>>(),
            "views": self.space_views(),
            "shown_view": shown,
        })
    }
}

/// The window mode that shows `view`: `<plugin>/<view>`, which no built-in mode's id can be.
pub fn view_mode(view: &ViewInfo) -> String {
    format!("{}/{}", view.plugin, view.id)
}
