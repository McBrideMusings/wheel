//! The agent pane while its wheeld restarts: a banner under the header, controls that act on the
//! server faded and deaf, the footer's "no agent" held back. The rules are `core/src/restart.rs`;
//! the directory's `Group::restarting` is the one record that the server said it was stopping.
use super::*;
use crate::restart::{Look, HEIGHT};

/// What a faded control says when hovered.
pub(super) const TIP: &str = "Server is restarting";

impl Client {
    /// Each render and each timer: moves the banner's phase from the directory's record and from
    /// whether every agent attached again, and arms the next frame while it animates.
    pub(super) fn tick_restart(&mut self, cx: &mut Context<Self>) {
        let group = crate::directory::groups().into_iter().find(|g| g.key == self.server());
        let restarting = group.as_ref().is_some_and(|g| g.restarting);
        if let Some(g) = group.filter(|_| restarting) {
            self.restart_name = g.name;
        }
        let resumed = self.link == Link::Up && !self.awaiting_layout && self.transcripts.values().all(|t| t.attaches > 0);
        let was = self.restart.phase();
        let live = self.restart.step(super::settings::now_ms(), restarting, resumed);
        let now = self.restart.phase();
        if was != now {
            self.log(format!("restart banner: {was:?} to {now:?}"));
        }
        if live && now == crate::restart::Phase::Back || was != now {
            self.redraw_in(16, cx);
        } else if live {
            // Entering: a frame per 16 ms until the banner is in.
            if self.restart.look(super::settings::now_ms()).is_some_and(|l| l.height < HEIGHT) {
                self.redraw_in(16, cx);
            }
        }
    }

    /// Controls that act on the server do nothing now.
    pub fn paused(&self) -> bool {
        self.restart.paused()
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

    /// The banner as this frame draws it, with the height it takes from the transcript.
    pub(super) fn restart_banner(&self) -> Option<(gpui::Div, f32)> {
        let look = self.restart.look(super::settings::now_ms())?;
        Some((banner(&look, &self.restart_name, &self.symbols), look.height))
    }
}

fn banner(look: &Look, server: &str, symbols: &title::Symbols) -> gpui::Div {
    let dot = if look.back { crate::racks::DONE } else { crate::racks::NEEDS_YOU };
    let (title, small) = if look.back { ("Back".to_owned(), "Conversation resumed") } else { (format!("{server} is restarting"), "Sending is paused. You can keep typing") };
    // The text swaps with a cross-fade: the old words fade out as the new ones fade in.
    let words = |title: String, small: &'static str, opacity: f32| div().absolute().top_0().left(px(0.)).h_full().flex().flex_col().justify_center().opacity(opacity)
        .child(div().text_size(px(13.)).text_color(rgb(crate::racks::TEXT_PRIMARY)).child(title))
        .child(div().text_size(px(11.)).text_color(rgb(crate::racks::TEXT_TERTIARY)).child(small));
    let mut text = div().relative().flex_1().h_full();
    if look.back && look.swap < 1. {
        text = text.child(words(format!("{server} is restarting"), "Sending is paused. You can keep typing", 1. - look.swap));
    }
    text = text.child(words(title, small, if look.back { look.swap } else { 1. }));
    let mark = if look.back {
        title::symbol(symbols, "checkmark.circle.fill", 16. * look.check, crate::racks::DONE).unwrap_or_else(|| div().child("✓").into_any_element())
    } else {
        wheel_views::status::drawn_arc(crate::racks::TEXT_SECONDARY).into_any_element()
    };
    div().flex_none().h(px(look.height)).overflow_hidden().opacity(look.opacity).child(
        div().relative().top(px(-look.offset)).mt(px(look.offset)).h(px(HEIGHT)).mx(px(4.)).px(px(10.)).flex().items_center().gap(px(10.)).rounded(px(8.)).bg(rgb(crate::racks::SURFACE_CARD))
            .child(div().w(px(16.)).h(px(16.)).flex_none().flex().items_center().justify_center().child(mark))
            .child(text)
            .child(div().w(px(8.)).h(px(8.)).flex_none().rounded_full().bg(rgb(dot))))
}
