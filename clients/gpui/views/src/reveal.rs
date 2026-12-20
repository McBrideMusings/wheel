//! A piece of a screen opening or closing in place: it takes a share of its own height, cut off at
//! the bottom, and fades by the same share.
use gpui::{AnyElement, App, AvailableSpace, Bounds, ContentMask, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, ParentElement as _, Pixels, Style, Styled as _, Window, div, px, relative, size};

/// `child` with `share` (0 to 1) of its height showing. `id` names it among its siblings.
pub fn reveal(id: impl Into<ElementId>, share: f32, child: impl IntoElement) -> Reveal {
    Reveal { id: id.into(), share, child: div().w_full().opacity(share.clamp(0., 1.)).child(child).into_any_element() }
}

pub struct Reveal {
    id: ElementId,
    share: f32,
    child: AnyElement,
}

impl IntoElement for Reveal {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Reveal {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, id: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        // Its whole height is the one it was last laid out at; the first time, the one it has at the window's width.
        let known = id.and_then(|id| window.with_element_state(id, |h: Option<Pixels>, _| (h, h.unwrap_or_default())));
        let whole = known.filter(|h| *h > px(0.)).unwrap_or_else(|| {
            let width = window.viewport_size().width;
            self.child.layout_as_root(size(AvailableSpace::Definite(width), AvailableSpace::MinContent), window, cx).height
        });
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = (whole * self.share).into();
        style.flex_shrink = 0.;
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, id: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        let whole = self.child.layout_as_root(size(AvailableSpace::Definite(bounds.size.width), AvailableSpace::MinContent), window, cx).height;
        if let Some(id) = id {
            window.with_element_state(id, |_: Option<Pixels>, _| ((), whole));
        }
        window.with_content_mask(Some(ContentMask { bounds }), |window| self.child.prepaint_at(bounds.origin, window, cx));
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        window.with_content_mask(Some(ContentMask { bounds }), |window| self.child.paint(window, cx));
    }
}
