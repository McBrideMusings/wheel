//! Web and browser views made ahead of time, one while the app is quiet, so a switch to a space
//! builds none: a WKWebView costs the main thread 25 to 110 ms.
use super::*;
use std::time::Duration;

/// The app has taken no event for this long before a view is made.
const QUIET_SECS: f64 = 0.5;
/// Between one view and the next.
const GAP: Duration = Duration::from_millis(500);

impl Client {
    /// The space holding `pane`, on screen or not.
    pub(super) fn space_of(&self, pane: &str) -> Option<&Space> {
        self.spaces.iter().find(|s| s.all().any(|l| l.id == pane))
    }
    /// Whether another window holds `space`'s views.
    pub(super) fn held_elsewhere(&self, space: &str) -> bool {
        crate::windows::with(|r| r.held_elsewhere(&self.window_id, self.endpoint.server(), space, &self.sessions))
    }
    /// The next pane whose view this client may make ahead of time: in the grid or popped, in any
    /// space. A pane drawn alone, a little window and a client not shown make only what they draw.
    fn next_unbuilt(&self) -> Option<&Leaf> {
        if self.is_solo() || self.is_little() || self.parked || self.awaiting_layout || self.link != Link::Up {
            return None;
        }
        // The first main window to ask keeps the job until it closes.
        if crate::windows::with(|r| r.builds_ahead.get_or_insert_with(|| self.window_id.clone()) != &self.window_id) {
            return None;
        }
        // A space another window holds has its views there.
        self.spaces.iter().filter(|s| !self.held_elsewhere(&s.id)).flat_map(|s| s.shown()).find(|l| self.native_view_waits(l) && self.may_make_view(&l.id))
    }
    pub(super) fn schedule_prebuild(&mut self, cx: &mut Context<Self>) {
        if self.prebuild_armed || self.next_unbuilt().is_none() {
            return;
        }
        self.prebuild_armed = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(GAP).await;
            let _ = this.update(cx, |client, cx| {
                client.prebuild_armed = false;
                if crate::appkit::window::seconds_since_input() >= QUIET_SECS {
                    client.prebuild_one();
                }
                client.schedule_prebuild(cx);
            });
        })
        .detach();
    }
    /// Make one view, hidden, at the size its pane has in its space, so its page lays out once.
    fn prebuild_one(&mut self) {
        let Some(leaf) = self.next_unbuilt().cloned() else { return };
        // A page nobody has opened starts no sound of its own.
        self.native.quiet_new_views(true);
        self.open_native_view(&leaf);
        self.native.quiet_new_views(false);
        crate::crash_guard::clear();
        self.made_ahead.insert(leaf.id.clone());
        let space = self.space_of(&leaf.id).map_or("none", |s| s.id.as_str());
        wheel_gpui_core::applog::info(wheel_gpui_core::applog::area::UI, &format!("pane {}: view made ahead for space {space}", leaf.id));
        let (w, h) = self.layout_size(&leaf.id);
        let top = if leaf.kind == "browser" { TITLE + CHROME } else { TITLE };
        let area = self.grid_area();
        let rect = [f64::from(area.x), f64::from(area.y + top), f64::from(w), f64::from((h - top).max(1.))];
        self.native.place(&leaf.id, rect, true, &[], 1.);
        self.placed.insert(leaf.id, (rect, true, vec![], 1.));
    }
}
