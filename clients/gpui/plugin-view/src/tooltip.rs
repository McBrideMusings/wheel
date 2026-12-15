//! The window's tooltips: one line of text in a dark box, shown by GPUI after the pointer rests
//! on an element that names one (`.tooltip(tip("…"))`, the Swift client's `.help`).
use gpui::{App, Context, Render, Window, div, prelude::*, rgb};
use std::cell::RefCell;

thread_local! {
    /// The text of the last tooltip painted, so a check can read what a hover shows.
    static SHOWN: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// A tooltip's view.
struct Tip(String);

/// A tooltip reading `text`.
pub fn tip(text: &str) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.to_owned();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

/// The text of the last tooltip painted, cleared by the read.
pub fn take_shown() -> Option<String> {
    SHOWN.with(|s| s.borrow_mut().take())
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Recorded at paint: GPUI lays out a cached view's stale tooltip each frame before it finds
        // the tooltip hidden, and paints only a shown one.
        let text = self.0.clone();
        div()
            .child(gpui::canvas(|_, _, _| (), move |_, _, _, _| SHOWN.with(|s| *s.borrow_mut() = Some(text.clone()))).absolute().size_0()).px_2().py_1().rounded_sm().bg(rgb(wheel_gpui_core::racks::BG_PANE)).border_1().border_color(rgb(wheel_gpui_core::racks::LINE_HAIRLINE)).text_xs().text_color(rgb(wheel_gpui_core::racks::TEXT_PRIMARY)).child(self.0.clone())
    }
}
