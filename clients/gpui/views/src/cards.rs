//! Cards an agent put in its transcript (`wheel agent card`), as the Mac client and the iPhone app
//! both draw them. A pane card is a line naming the pane and its space with an Open button, over
//! the request its agent waits on or the last line of its latest reply; an artifact card is a
//! link. What a press does is the caller's: the Mac shows the pane or opens the page under the
//! link, the phone shows the pane or opens the page in a sheet.
use gpui::{AnyElement, ParentElement as _, Styled as _, div, prelude::FluentBuilder as _, px, rgb};
use wheel_gpui_core::racks::{self, Hands};

/// Racks.Space.cardPadding and Racks.Radius.previewCard.
pub const PADDING: f32 = 14.;
pub const RADIUS: f32 = 20.;
/// The most lines of an agent's latest reply a card shows; the body wraps to two more.
pub const REPLY_LINES: usize = 1;

/// A pane card: the pane's `tile`, `title` (its name and its space), `open` (the Open button,
/// from [`open_button`]) and the `body` under a rule when there is one.
pub fn pane_card(tile: AnyElement, title: String, open: AnyElement, body: &str) -> gpui::Div {
    let head = div()
        .px(px(PADDING))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .child(tile)
        .child(div().flex_1().min_w_0().truncate().text_size(px(racks::size::CAPTION)).text_color(rgb(racks::TEXT_SECONDARY)).child(title))
        .child(open);
    frame()
        .child(head)
        .when(!body.is_empty(), |d| {
            d.child(div().h(px(1.)).bg(rgb(racks::LINE_HAIRLINE))).child(
                div()
                    .p(px(PADDING))
                    .text_size(px(racks::size::TOOL_ROW))
                    .text_color(rgb(racks::TEXT_PRIMARY))
                    .line_clamp(REPLY_LINES + 2)
                    .child(body.to_owned()),
            )
        })
}

/// A card whose pane is gone.
pub fn closed_card(pane: &str) -> gpui::Div {
    frame()
        .p(px(PADDING))
        .gap(px(4.))
        .child(div().text_size(px(racks::size::CAPTION)).text_color(rgb(racks::TEXT_SECONDARY)).child(format!("Pane {pane}")))
        .child(div().text_color(rgb(racks::TEXT_SECONDARY)).child("This pane is closed."))
}

/// A card's Open: "Open ›", as tall as a `hands` press needs.
pub fn open_button(id: String, hands: Hands) -> gpui::Stateful<gpui::Div> {
    use gpui::InteractiveElement as _;
    div()
        .id(gpui::ElementId::Name(id.into()))
        .relative()
        .flex_none()
        .min_h(px(hands.hit()))
        .flex()
        .items_center()
        .cursor_pointer()
        .text_size(px(racks::size::CAPTION))
        .text_color(rgb(racks::TEXT_SECONDARY))
        .child("Open ›")
}

/// An artifact card's link: its `icon`, the artifact's name and scope, in the accent colour.
pub fn artifact_link(id: String, icon: AnyElement, name: &str, scope: &str) -> gpui::Stateful<gpui::Div> {
    use gpui::InteractiveElement as _;
    div()
        .id(gpui::ElementId::Name(id.into()))
        .relative()
        .py(px(4.))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .cursor_pointer()
        .child(icon)
        .child(div().truncate().text_color(rgb(racks::ACCENT)).child(name.to_owned()))
        .child(div().truncate().text_size(px(racks::size::CAPTION)).text_color(rgb(racks::TEXT_SECONDARY)).child(format!("artifact · {scope}")))
}

/// A card this build does not draw.
pub fn unknown_card() -> gpui::Div {
    frame().p(px(PADDING)).child(div().text_color(rgb(racks::TEXT_SECONDARY)).child("A card this version of Wheel does not draw."))
}

fn frame() -> gpui::Div {
    div().flex().flex_col().rounded(px(RADIUS)).bg(rgb(racks::SURFACE_CODE)).border(px(1.)).border_color(rgb(racks::LINE_HAIRLINE)).overflow_hidden()
}
