//! The one way a view of ours is drawn cached.
use gpui::{AnyView, App, Entity, Render, StyleRefinement};

/// `view`, replayed until something notifies it.
pub fn cached<V: Render>(view: &Entity<V>, style: StyleRefinement, cx: &App) -> AnyView {
    // GPUI drops a notify of a view the last frame did not access, and a replay repeats only the
    // accesses first made inside the view's own draw, which its making in that same frame is not.
    view.read(cx);
    AnyView::from(view.clone()).cached(style)
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, Context, Entity, IntoElement, Render, StyleRefinement, Styled as _, TestAppContext, Window, px};

    struct Inner(usize);
    impl Render for Inner {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.0 += 1;
            gpui::div()
        }
    }

    #[derive(Default)]
    struct Outer(Option<Entity<Inner>>);
    impl Render for Outer {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let inner = self.0.get_or_insert_with(|| cx.new(|_| Inner(0))).clone();
            super::cached(&inner, StyleRefinement::default().w(px(10.)).h(px(10.)), cx)
        }
    }

    #[gpui::test]
    fn a_view_made_while_drawing_still_draws_when_notified_after_a_replay(cx: &mut TestAppContext) {
        let (outer, cx) = cx.add_window_view(|_, _| Outer::default());
        let inner = outer.read_with(cx, |o, _| o.0.clone().expect("the first frame makes it"));
        let draw = |cx: &mut gpui::VisualTestContext| cx.update(|window, cx| window.draw(cx).clear());
        let drawn = |cx: &mut gpui::VisualTestContext| inner.read_with(cx, |i, _| i.0);
        let first = drawn(cx);
        draw(cx);
        assert_eq!(drawn(cx), first, "a frame with nothing changed replays it");
        inner.update(cx, |_, cx| cx.notify());
        draw(cx);
        assert_eq!(drawn(cx), first + 1);
    }
}
