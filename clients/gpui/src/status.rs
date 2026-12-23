//! A pane's or space's status drawn as a mark: a 9 px dot or, while a turn runs, a 12 px arc
//! turning once a second. The words, ranks and ordering are `wheel_gpui_core::status`.
use gpui::{AnyElement, canvas, div, prelude::*, px, rgb};
use std::collections::HashSet;
use wheel_gpui_core::layout::Space;
use wheel_proto::PaneStatus;
pub use wheel_gpui_core::status::*;

/// The mark for `status`, or none for a rank `shown` leaves out, its tooltip the status's
/// `label`. A working mark takes the arc's 12 px slot, every other a 9 px dot
/// centred in the same slot so a mark never moves its neighbours when its rank changes.
pub fn dot(status: &PaneStatus, shown: &HashSet<&'static str>, id: impl Into<gpui::ElementId>) -> Option<AnyElement> {
    if !shown.contains(rank(status)) {
        return None;
    }
    // Hovering the mark names its status, as the Swift client's `.help(status.label)` does.
    let slot = div().id(id.into()).tooltip(crate::tooltip::tip(&label(status))).w(px(12.)).h(px(12.)).flex().items_center().justify_center().flex_none();
    let mark = match status {
        PaneStatus::Working { .. } => return Some(slot.child(arc(BLUE)).into_any_element()),
        PaneStatus::NeedsYou { .. } => div().w(px(9.)).h(px(9.)).rounded_full().bg(rgb(ORANGE)),
        PaneStatus::Stopped { .. } => div().w(px(9.)).h(px(9.)).rounded_full().border(px(1.8)).border_color(rgb(RED)),
        PaneStatus::Done => div().w(px(9.)).h(px(9.)).rounded_full().bg(rgb(BLUE)),
        PaneStatus::Idle => div().w(px(9.)).h(px(9.)).rounded_full().bg(rgb(GREEN)),
    };
    Some(slot.child(mark).into_any_element())
}

/// The 3/4 arc, 1.8 px wide with round ends, turning clockwise once a second in eight steps. The
/// drawing backend turns it (`gpui_macos::spinner_mark`), so it asks for no frames.
pub fn arc(color: u32) -> impl IntoElement {
    canvas(move |_, _, _| (), move |bounds, _, window, _| window.paint_quad(gpui_macos::spinner_mark(bounds, rgb(color).into()))).w(px(12.)).h(px(12.))
}

/// Letter `i` of `n` of the running line: the drawing backend sweeps the band over it
/// (`gpui_macos::shimmer_mark`), so it asks for no frames.
pub fn shimmer_letter(bounds: gpui::Bounds<gpui::Pixels>, color: gpui::Hsla, i: usize, n: usize, window: &mut gpui::Window) {
    use wheel_gpui_core::running::{SHIMMER_LIGHT, SHIMMER_PERIOD, shimmer};
    let step = wheel_views::status::AMBIENT_FRAME.as_secs_f32();
    let curve = gpui_macos::Shimmer { brightness: |i, n, secs| shimmer(i, n, secs) * SHIMMER_LIGHT, period: SHIMMER_PERIOD, step };
    window.paint_quad(gpui_macos::shimmer_mark(bounds, color, i, n, curve));
}

/// A space's agents as marks: one per agent pane, most urgent first, the 12 px slots overlapping
/// by 2 px, at most `AGENT_DOT_LIMIT` and then `+N`; the space's own status when no pane sent
/// one. None when nothing draws a mark.
pub fn space_dots(space: &Space, shown: &HashSet<&'static str>) -> Option<gpui::Div> {
    let (marks, more) = space_marks(space, shown, AGENT_DOT_LIMIT);
    if marks.is_empty() {
        return None;
    }
    let mut row = div().flex().items_center().gap(px(3.)).flex_none();
    let mut dots = div().flex().items_center().flex_none();
    for (i, status) in marks.iter().enumerate() {
        if let Some(mark) = dot(status, shown, gpui::ElementId::Name(format!("space-dot-{}-{i}", space.id).into())) {
            dots = dots.child(if i > 0 { div().ml(px(-2.)).child(mark) } else { div().child(mark) });
        }
    }
    row = row.child(dots);
    if more > 0 {
        row = row.child(div().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(format!("+{more}")));
    }
    Some(row)
}
