//! The modes a window offers (wheel-0but.9): the built-in ones (`header::MODES`) less any the
//! shown space's `[[mode]]` entries hide, then each plugin mode those entries add. A plugin mode's
//! body is the page wheeld keeps for the mode's artifact (`mode_page`), drawn in a native slot over
//! the grid's area the way a plugin pane's `WebView{artifact}` is.
use super::*;
use wheel_gpui_core::native::Embedded;
use wheel_proto::{ArtifactScope, ModeInfo};

/// The embed slot key the window's mode page goes under.
pub(super) const SLOT: &str = "mode-page";

/// The page asked for the window's plugin mode: the request in flight, then the page id and where
/// the artifact resolved, or wheeld's refusal.
#[derive(Debug, Default)]
pub struct ModePageAsk {
    pub space: String,
    pub mode: String,
    pub req: Option<u64>,
    pub artifact: String,
    pub id: Option<String>,
    pub scope: Option<ArtifactScope>,
    pub error: Option<String>,
}

impl Client {
    /// The modes the menu and the palette list now, as (id, title, icon), in order: the built-in
    /// ones the shown space's entries do not hide, then its plugin modes.
    pub fn modes_offered(&self) -> Vec<(String, String, String)> {
        let list: &[ModeInfo] = self.space_id.as_ref().and_then(|s| self.modes.get(s)).map_or(&[], Vec::as_slice);
        let hidden = |id: &str| list.iter().any(|m| m.id == id && m.hidden);
        let built_in = header::MODES.iter().filter(|m| !hidden(m.0)).map(|(id, title, icon)| ((*id).to_owned(), (*title).to_owned(), (*icon).to_owned()));
        let plugins = list.iter()
            .filter(|m| !m.hidden && m.artifact.is_some() && !header::MODES.iter().any(|b| b.0 == m.id))
            .map(|m| (m.id.clone(), m.label.clone(), m.icon.clone()));
        built_in.chain(plugins).collect()
    }

    pub fn mode_offered(&self, id: &str) -> bool {
        self.modes_offered().iter().any(|m| m.0 == id)
    }

    /// Whether the window shows a plugin mode, whose body is its artifact's page.
    pub fn in_plugin_mode(&self) -> bool {
        !header::MODES.iter().any(|m| m.0 == self.mode)
    }

    /// The `[[mode]]` lists a `status` reply carries, by space id.
    pub(super) fn take_status_modes(&mut self, modes: &std::collections::BTreeMap<String, Vec<ModeInfo>>) {
        self.modes = modes.clone().into_iter().collect();
    }

    /// `modes_changed`, and wheeld's answer to a `mode_page`. Returns whether it was one.
    pub(super) fn on_mode_message(&mut self, message: &ServerMsg) -> bool {
        match message {
            ServerMsg::ModesChanged { space, modes } => {
                // A shown mode's page goes when its entry names another artifact or goes, and a
                // refusal is asked again once the space's entries change: wheeld drops the page.
                if self.modes.get(space) != Some(modes)
                    && let Some(ask) = self.mode_page.as_ref().filter(|a| a.space == *space)
                {
                    let names = modes.iter().find(|m| m.id == ask.mode && !m.hidden).and_then(|m| m.artifact.as_deref());
                    if ask.error.is_some() || (ask.id.is_some() && names != Some(ask.artifact.as_str())) {
                        self.mode_page = None;
                    }
                }
                if self.modes.get(space) != Some(modes) {
                    let listed: Vec<String> = modes.iter().map(|m| if m.hidden { format!("{} hidden", m.id) } else { m.id.clone() }).collect();
                    self.log(format!("modes for {space}: {}", if listed.is_empty() { "none".to_owned() } else { listed.join(", ") }));
                    self.modes.insert(space.clone(), modes.clone());
                }
                true
            }
            ServerMsg::ModePage { req, artifact, scope, id, .. } => {
                let Some(ask) = self.mode_page.as_mut().filter(|a| a.req == Some(*req)) else { return true };
                ask.req = None;
                ask.artifact = artifact.clone();
                ask.id = Some(id.clone());
                ask.scope = Some(*scope);
                ask.error = None;
                true
            }
            ServerMsg::Error { req: Some(req), message, .. } => {
                let Some(ask) = self.mode_page.as_mut().filter(|a| a.req == Some(*req)) else { return false };
                ask.req = None;
                ask.id = None;
                ask.error = Some(message.clone());
                true
            }
            _ => false,
        }
    }

    /// A new connection: wheeld may have restarted and forgotten the page, so it is asked again.
    pub(super) fn modes_link_up(&mut self) {
        self.mode_page = None;
    }

    /// The connection dropped: no answer to a `mode_page` asked on it comes.
    pub(super) fn modes_link_down(&mut self) {
        if let Some(ask) = self.mode_page.as_mut() {
            ask.req = None;
        }
    }

    /// Each frame: leave a plugin mode the shown space no longer offers, and ask wheeld for the
    /// page of the one the window shows (once per space and mode, again after a new connection).
    pub(super) fn sync_mode(&mut self) {
        let space = self.space_id.clone().unwrap_or_default();
        // A hidden built-in is left as a plugin mode the space stopped offering is; `spaces` never hides.
        if self.modes.contains_key(&space) && !self.mode_offered(&self.mode.clone()) {
            self.log(format!("mode {}: space {space} does not offer it; showing spaces", self.mode));
            self.set_mode("spaces");
        }
        if !self.in_plugin_mode() || space.is_empty() {
            self.mode_page = None;
            return;
        }
        if self.mode_page.as_ref().is_none_or(|a| a.space != space || a.mode != self.mode) {
            self.mode_page = Some(ModePageAsk { space: space.clone(), mode: self.mode.clone(), ..Default::default() });
        }
        let lacking = self.server_offer.as_ref().map(|o| !o.has("mode_page"));
        let up = self.link == Link::Up;
        let req = self.next_req;
        let Some(ask) = self.mode_page.as_mut() else { return };
        if ask.id.is_some() || ask.req.is_some() || ask.error.is_some() || !up {
            return;
        }
        match lacking {
            Some(true) => ask.error = Some("This wheeld cannot show a plugin mode".into()),
            Some(false) => {
                ask.req = Some(req);
                self.next_req += 1;
                let mode = self.mode.clone();
                self.send(&ClientMsg::ModePage { req: Some(req), space, mode });
            }
            // wheeld's offer comes with its first status; the page is asked for then.
            None => {}
        }
    }

    /// The native slot the mode's page shows in, placed on the grid's area: None while the window
    /// shows no plugin mode or wheeld has not named a page.
    pub(super) fn mode_slot(&self) -> Option<(String, Embedded, Placement)> {
        if !self.in_plugin_mode() || self.is_little() {
            return None;
        }
        let ask = self.mode_page.as_ref()?;
        let (Some(id), Some(scope), None) = (&ask.id, ask.scope, &ask.error) else { return None };
        let cwd = self.space().map(|s| s.cwd.clone()).unwrap_or_default();
        let what = Embedded::Artifact { id: id.clone(), name: ask.artifact.clone(), scope: scope.name().into(), cwd, ws: self.endpoint.ws.clone() };
        let r = self.grid_area();
        let over: Vec<[f64; 4]> = self.tray_holes().into_iter().chain(self.edge_bar()).chain(self.toast_frames.borrow().iter().copied())
            .map(|h| [f64::from(h.x), f64::from(h.y), f64::from(h.w), f64::from(h.h)]).collect();
        let hidden = self.server_stopped_notice() || !matches!(self.link, Link::Up);
        Some((SLOT.to_owned(), what, ([f64::from(r.x), f64::from(r.y), f64::from(r.w), f64::from(r.h)], hidden, over, f64::from(self.link_opacity()))))
    }

    /// What a plugin mode's body says while its page is not showing: opening, or why not.
    pub(super) fn mode_page_note(&self) -> Option<String> {
        if !self.in_plugin_mode() {
            return None;
        }
        match self.mode_page.as_ref() {
            Some(ModePageAsk { error: Some(e), .. }) => Some(e.clone()),
            Some(ModePageAsk { id: Some(_), .. }) => None,
            _ => Some(format!("Opening {}", self.mode)),
        }
    }

    /// The window's modes as `/state` `modes` carries them.
    pub fn modes_json(&self) -> serde_json::Value {
        serde_json::json!({
            "mode": self.mode,
            "offered": self.modes_offered().iter().map(|(id, title, icon)| serde_json::json!({"id": id, "title": title, "icon": icon})).collect::<Vec<_>>(),
            "page": self.mode_page.as_ref().map(|a| serde_json::json!({"space": a.space, "mode": a.mode, "id": a.id, "artifact": a.artifact, "error": a.error, "asking": a.req.is_some()})),
            "slot": self.embed_slots.get(SLOT).map(|(_, p)| p.as_ref().map(|p| serde_json::json!({"rect": p.0, "hidden": p.1}))),
        })
    }
}
