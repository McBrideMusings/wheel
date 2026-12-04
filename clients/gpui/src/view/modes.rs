//! The modes a window offers: the built-in ones (`header::MODES`). Each space's plugin views
//! (`[[view]]`, ADR-0064) are kept as wheeld lists them, in `status` and `views_changed`.
use super::*;
use wheel_proto::ViewInfo;

impl Client {
    /// The modes the menu and the palette list now, as (id, title, icon), in order.
    pub fn modes_offered(&self) -> Vec<(String, String, String)> {
        header::MODES.iter().map(|(id, title, icon)| ((*id).to_owned(), (*title).to_owned(), (*icon).to_owned())).collect()
    }

    pub fn mode_offered(&self, id: &str) -> bool {
        header::MODES.iter().any(|m| m.0 == id)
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

    /// Each frame: a restored window whose saved mode this client does not offer shows Spaces.
    pub(super) fn sync_mode(&mut self) {
        if !self.mode_offered(&self.mode.clone()) {
            self.log(format!("mode {}: not offered; showing spaces", self.mode));
            self.set_mode("spaces");
        }
    }

    /// The window's modes as `/state` `modes` carries them, with the shown space's views.
    pub fn modes_json(&self) -> serde_json::Value {
        let views: &[ViewInfo] = self.space_id.as_ref().and_then(|s| self.views.get(s)).map_or(&[], Vec::as_slice);
        serde_json::json!({
            "mode": self.mode,
            "offered": self.modes_offered().iter().map(|(id, title, icon)| serde_json::json!({"id": id, "title": title, "icon": icon})).collect::<Vec<_>>(),
            "views": views,
        })
    }
}
