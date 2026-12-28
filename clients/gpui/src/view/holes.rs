//! Where this frame's popovers drew: each is cut out of the native views, which draw over GPUI,
//! so the rest of every view stays on screen beside it.
use std::cell::RefCell;

use gpui::{IntoElement, Styled};

use crate::layout::Rect;

/// A window's popovers this frame: each rect with its corner radius, and whether one dims the rest.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Drawn {
    pub rects: Vec<(Rect, f64)>,
    pub scrim: bool,
}

thread_local! {
    static DRAWN: RefCell<Drawn> = RefCell::default();
}

/// Forget what was drawn: a window's frame begins.
pub(super) fn begin() {
    take();
}

/// What the frame drew: its last paint takes it.
pub(super) fn take() -> Drawn {
    DRAWN.with(|d| std::mem::take(&mut *d.borrow_mut()))
}

pub(super) fn add(rect: Rect, radius: f64) {
    DRAWN.with(|d| d.borrow_mut().rects.push((rect, radius)));
}

/// A child of a popover's card: the card's box, border included, shows over the native views.
pub(super) fn hole(radius: f32) -> impl IntoElement {
    gpui::canvas(|_, _, _| (), move |b, _, _, _| {
        add(Rect { x: b.origin.x.as_f32(), y: b.origin.y.as_f32(), w: b.size.width.as_f32(), h: b.size.height.as_f32() }, f64::from(radius));
    })
    .absolute()
    .top(gpui::px(-1.))
    .left(gpui::px(-1.))
    .right(gpui::px(-1.))
    .bottom(gpui::px(-1.))
}

/// A child of a dimmed backdrop: the native views dim as what GPUI draws under it does.
pub(super) fn scrim() -> impl IntoElement {
    gpui::canvas(|_, _, _| (), |_, _, _, _| DRAWN.with(|d| d.borrow_mut().scrim = true)).absolute().size_0()
}
