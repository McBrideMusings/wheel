//! The view a terminal's output redraws the window through. A terminal pane paints from the
//! client's own model of its term, so new output needs one frame, not the agent bodies: notifying
//! the `Client` would draw every agent body again (`Client::observe_bodies`), at the rate the
//! program prints. Notifying this view marks the `Client` above it dirty for the frame and
//! nothing else.
use gpui::{Context, IntoElement, Render, Window, div};

pub struct TermFeed;

impl Render for TermFeed {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
