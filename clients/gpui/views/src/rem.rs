//! A div whose children lay out, prepaint and paint at their own rem size, so a subtree drawn in
//! rems (the transcript) scales as one without touching the rest of the window. Zed's
//! `ui::WithRemSize`, which this crate does not depend on.
use gpui::{AnyElement, App, Bounds, Div, DivFrameState, Element, ElementId, GlobalElementId, Hitbox, IntoElement, LayoutId, ParentElement, Pixels, StyleRefinement, Styled, Window, div};

pub struct RemScope {
    div: Div,
    rem: Pixels,
}

impl RemScope {
    pub fn new(rem: impl Into<Pixels>) -> Self {
        Self { div: div(), rem: rem.into() }
    }
}

impl Styled for RemScope {
    fn style(&mut self) -> &mut StyleRefinement {
        self.div.style()
    }
}

impl ParentElement for RemScope {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.div.extend(elements)
    }
}

impl Element for RemScope {
    type RequestLayoutState = DivFrameState;
    type PrepaintState = Option<Hitbox>;

    fn id(&self) -> Option<ElementId> {
        Element::id(&self.div)
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        Element::source_location(&self.div)
    }

    fn request_layout(&mut self, id: Option<&GlobalElementId>, inspector_id: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, Self::RequestLayoutState) {
        window.with_rem_size(Some(self.rem), |window| self.div.request_layout(id, inspector_id, window, cx))
    }

    fn prepaint(&mut self, id: Option<&GlobalElementId>, inspector_id: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, state: &mut Self::RequestLayoutState, window: &mut Window, cx: &mut App) -> Self::PrepaintState {
        window.with_rem_size(Some(self.rem), |window| self.div.prepaint(id, inspector_id, bounds, state, window, cx))
    }

    fn paint(&mut self, id: Option<&GlobalElementId>, inspector_id: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, state: &mut Self::RequestLayoutState, hitbox: &mut Self::PrepaintState, window: &mut Window, cx: &mut App) {
        window.with_rem_size(Some(self.rem), |window| self.div.paint(id, inspector_id, bounds, state, hitbox, window, cx))
    }
}

impl IntoElement for RemScope {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}
