//! An element laid out at one size and drawn smaller: the session overview's pane previews.
//! What it draws takes no taps; the caller puts its own control over it.
use gpui::{AnyElement, App, Bounds, Element, ElementId, GlobalElementId, IntoElement, LayoutId, Pixels, Size, Style, Window, px, size};

pub struct Shrink {
    child: AnyElement,
    layout: Size<Pixels>,
    scale: f32,
}

/// `child` laid out in `layout` and drawn at `scale` times that.
pub fn shrink(child: impl IntoElement, layout: Size<Pixels>, scale: f32) -> Shrink {
    Shrink { child: child.into_any_element(), layout, scale }
}

/// The size `layout` takes on screen at `scale`.
pub fn shrunk(layout: Size<Pixels>, scale: f32) -> Size<Pixels> {
    size(px(f32::from(layout.width) * scale), px(f32::from(layout.height) * scale))
}

impl Element for Shrink {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default();
        let on_screen = shrunk(self.layout, self.scale);
        style.size = on_screen.map(Into::into);
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        let scale = self.scale;
        let origin = bounds.origin.map(|v| v / scale);
        let layout = self.layout;
        let child = &mut self.child;
        window.with_scale(scale, |window| {
            child.prepaint_as_root(origin, layout.map(Into::into), window, cx);
        });
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        let scale = self.scale;
        let child = &mut self.child;
        window.with_scale(scale, |window| child.paint(window, cx));
    }
}

impl IntoElement for Shrink {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, InteractiveElement as _, Modifiers, MouseButton, ParentElement as _, Render, Styled as _, canvas, div, point};
    use std::{cell::RefCell, rc::Rc};

    #[derive(Default)]
    struct Seen {
        outer: Option<Bounds<Pixels>>,
        inner: Option<Bounds<Pixels>>,
        inner_scale: Option<f32>,
        clicks: usize,
    }

    #[gpui::test]
    fn a_shrunk_child_lays_out_at_its_size_draws_at_the_scale_and_takes_no_click(cx: &mut gpui::TestAppContext) {
        struct Page(Rc<RefCell<Seen>>);
        impl Render for Page {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let (a, b, c) = (self.0.clone(), self.0.clone(), self.0.clone());
                let child = div()
                    .size_full()
                    .relative()
                    .child(canvas(move |bounds, window, _| {
                        let mut seen = b.borrow_mut();
                        seen.inner = Some(bounds);
                        seen.inner_scale = Some(window.scale_factor());
                    }, |_, _, _, _| {}).absolute().inset_0())
                    .on_mouse_down(MouseButton::Left, move |_, _, _| c.borrow_mut().clicks += 1);
                div().flex().flex_row().items_start().pl(px(40.)).pt(px(20.)).child(
                    div().relative().child(shrink(child, size(px(390.), px(515.)), 0.5)).child(canvas(move |bounds, _, _| a.borrow_mut().outer = Some(bounds), |_, _, _, _| {}).absolute().inset_0()),
                )
            }
        }
        let seen = Rc::new(RefCell::new(Seen::default()));
        let (_, cx) = cx.add_window_view(|_, _| Page(seen.clone()));
        cx.update(|window, cx| window.draw(cx).clear());
        let base = cx.update(|window, _| window.scale_factor());
        cx.simulate_click(point(px(100.), px(100.)), Modifiers::none());
        cx.simulate_click(point(px(250.), px(250.)), Modifiers::none());
        let seen = seen.borrow();
        let outer = seen.outer.expect("the shrink was laid out");
        assert_eq!((f32::from(outer.origin.x), f32::from(outer.origin.y)), (40., 20.));
        assert_eq!((f32::from(outer.size.width), f32::from(outer.size.height)), (195., 257.5));
        let inner = seen.inner.expect("the child was laid out");
        assert_eq!((f32::from(inner.origin.x), f32::from(inner.origin.y)), (80., 40.));
        assert_eq!((f32::from(inner.size.width), f32::from(inner.size.height)), (390., 515.));
        assert_eq!(seen.inner_scale, Some(base * 0.5));
        assert_eq!(seen.clicks, 0);
    }
}
