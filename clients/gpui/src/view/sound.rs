//! The speaker beside a pane or a space that makes sound where nobody sees it. The registry
//! (`crate::sound`) is the app's, since a sidebar lists spaces whose views another window's client,
//! or another server's kept one, holds; this tells it what this window hears and shows, and draws
//! the symbol from it.
use super::*;
use std::collections::BTreeSet;

/// The SF Symbol of the speaker.
const SPEAKER: &str = "speaker.wave.2";

impl Client {
    /// The pane host heard the native view `key` start or stop.
    pub(super) fn sound_heard(&mut self, key: &str, playing: bool, cx: &mut Context<Self>) {
        // A pane drawn alone for a shot is nobody's view. A kept page plays on, so its pane and
        // space carry the speaker, and opening the pane closes it.
        if self.solo.as_ref().is_some_and(|s| !s.kept) {
            return;
        }
        // An artifact card's page has an id of its own: it counts for its agent's pane.
        let key = self.card_holders.get(key).map_or_else(|| key.to_owned(), |pane| format!("{pane}#{key}"));
        let changed = crate::sound::heard(&self.window_id, self.server(), &key, playing);
        let pane = crate::sound::pane_of(&key);
        let unseen = crate::sound::any(self.server(), [pane]);
        self.log(format!("sound: {key} on {} {}, {}", self.server(), if playing { "started" } else { "stopped" }, if unseen { "not shown" } else { "shown or silent" }));
        if changed {
            crate::refresh_windows(cx);
        }
    }

    /// Say which panes this window shows, as the frame just laid them out: not one under a zoomed pane.
    pub(super) fn sync_sound(&mut self, cx: &mut Context<Self>) {
        if self.solo.is_some() {
            return;
        }
        let zoomed = self.zoomed_here();
        let covered = |pane: &str| zoomed.is_some_and(|z| z != pane) && self.grid_drawn.iter().any(|(id, _)| id == pane);
        let shown: BTreeSet<String> = self.drawn_now.iter().filter(|p| !covered(p)).cloned().chain(self.view_drawn.clone()).collect();
        self.sounds_shown(shown, cx);
    }

    /// This client's window shows another server's client now, and none of its panes.
    pub(super) fn sound_parked(&mut self, cx: &mut Context<Self>) {
        self.sounds_shown(BTreeSet::new(), cx);
    }

    fn sounds_shown(&self, panes: BTreeSet<String>, cx: &mut Context<Self>) {
        if crate::sound::shown(&self.window_id, self.server(), panes) {
            crate::refresh_windows(cx);
        }
    }

    /// Whether `space` holds a pane that sounds where it is not shown.
    pub(super) fn space_sounds(&self, space: &Space) -> bool {
        crate::sound::any(self.server(), space.all().map(|l| l.id.as_str()))
    }

    /// Whether session `session` of server `host` holds such a pane; any session of it with None.
    pub(super) fn session_sounds(groups: &[crate::directory::Group], host: &str, session: Option<&str>) -> bool {
        groups.iter().filter(|g| g.key == host).flat_map(|g| &g.tabs).filter(|(id, _)| session.is_none_or(|s| s == id)).flat_map(|(_, tabs)| tabs).any(|t| t.sounds(host))
    }

    /// Whether a space sounds that the title row has no tab for: another session's or server's.
    pub(super) fn sound_elsewhere(&self) -> bool {
        let here: HashSet<&str> = self.session_spaces().iter().map(|s| s.id.as_str()).collect();
        crate::directory::groups().iter().any(|g| {
            g.tabs.iter().flat_map(|(_, tabs)| tabs).any(|t| !(g.key == self.server() && here.contains(t.id.as_str())) && t.sounds(&g.key))
        })
    }

    /// The speaker while `on`, `size` points, between an icon and the name after it.
    pub(super) fn speaker(&self, on: bool, size: f32) -> Option<gpui::Div> {
        on.then(|| div().flex_none().children(self.symbol(SPEAKER, size, crate::racks::TEXT_PRIMARY)))
    }

    /// `/state`'s `sound`.
    pub(super) fn sound_json(&self) -> serde_json::Value {
        serde_json::json!({
            "unseen": crate::sound::unseen().iter().map(|(server, pane)| serde_json::json!({"server": server, "pane": pane})).collect::<Vec<_>>(),
            "sounding": crate::sound::sounding(&self.window_id, self.server()),
        })
    }
}
