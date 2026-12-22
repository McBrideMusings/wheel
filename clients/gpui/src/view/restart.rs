//! This window while its server restarts: its panes are darkened and take no input, and it tells
//! the directory when its agents are back. The record is the directory's `Group::restart`.
use super::*;
use crate::restart::{Phase, Restart, Step};

/// What a faded control says when hovered.
pub(super) const TIP: &str = "Server is restarting";

impl Client {
    /// The restart of the server this window shows.
    pub(super) fn server_restart(&self) -> Restart {
        crate::directory::groups().into_iter().find(|g| g.key == self.server()).map_or_else(Restart::default, |g| g.restart)
    }

    /// Each render and each timer.
    pub(super) fn tick_restart(&mut self, cx: &mut Context<Self>) {
        let now = self.server_restart();
        let was = std::mem::replace(&mut self.restart, now);
        if now.stopped() && !was.stopped() {
            // The agents went with the old server: no spinner, timer or Stop button stays.
            for transcript in self.transcripts.values_mut() {
                transcript.interrupted();
            }
            crate::layout::clear_statuses(&mut self.spaces);
        }
        self.native.freeze(now.blocks());
        if was.blocks() != now.blocks() {
            if now.blocks() {
                // A native view holding the keyboard gives it up, as its pane takes no clicks.
                self.native.focus("");
            }
            cx.notify();
        }
    }

    /// Reconnect agents is done once every agent this window draws has its conversation back.
    pub(super) fn tell_reconnected(&mut self, drawn: &[String]) {
        let restart = self.restart;
        if restart.phase() != Phase::Running || restart.step() != Some(Step::Reconnect) || self.link != Link::Up || self.awaiting_layout {
            return;
        }
        if drawn.iter().all(|a| self.transcripts.get(a).is_some_and(|t| t.current())) {
            crate::directory::ask(crate::directory::Ask::Resumed { server: self.server().to_owned() });
        }
    }

    /// Controls that act on the server do nothing now.
    pub fn paused(&self) -> bool {
        self.restart.blocks()
    }

    /// `el` faded to 40% and covered by a layer that takes the clicks and says why, while the
    /// server restarts; `el` itself otherwise.
    pub(super) fn guarded(&self, id: &str, el: impl IntoElement) -> gpui::AnyElement {
        if !self.paused() {
            return el.into_any_element();
        }
        div().relative().flex_none().opacity(0.4).child(el)
            .child(div().id(gpui::ElementId::Name(format!("paused-{id}").into())).absolute().top_0().left_0().size_full().occlude().tooltip(crate::tooltip::tip(TIP)))
            .into_any_element()
    }
}
