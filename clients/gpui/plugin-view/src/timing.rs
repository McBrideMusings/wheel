//! Where a frame's time went, by pane and component, for the slow-frame log line. A frame is open
//! between `begin_frame` and `end_frame`; outside one (wheeld's headless draw) nothing is recorded.
//! Every span keeps only its own time, so a pane's total is the sum of its spans.
use gpui::{AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, Window};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Frame {
    /// The time each open span's children took.
    open: Vec<Duration>,
    costs: HashMap<(Rc<str>, Option<&'static str>), Duration>,
    labels: HashMap<String, String>,
}

thread_local! {
    static FRAME: RefCell<Option<Frame>> = const { RefCell::new(None) };
}

/// One pane's share of a frame, in ms.
#[derive(Debug, Clone, PartialEq)]
pub struct PaneCost {
    pub pane: String,
    pub label: String,
    pub ms: f64,
    /// Each component's own time, costliest first.
    pub kinds: Vec<(&'static str, f64)>,
    /// What no component accounts for: layout, and the pane's own drawing.
    pub other: f64,
}

pub fn begin_frame() {
    FRAME.with_borrow_mut(|f| *f = Some(Frame::default()));
}

pub fn open() -> bool {
    FRAME.with_borrow(Option::is_some)
}

/// Names `pane` in this frame's report.
pub fn label(pane: &str, name: &str) {
    FRAME.with_borrow_mut(|f| {
        if let Some(f) = f {
            f.labels.insert(pane.to_owned(), name.to_owned());
        }
    });
}

/// Runs `work` and charges its time, less its inner spans', to `pane` and `kind`.
pub fn span<R>(pane: &Rc<str>, kind: Option<&'static str>, work: impl FnOnce() -> R) -> R {
    let recording = FRAME.with_borrow_mut(|f| f.as_mut().map(|f| f.open.push(Duration::ZERO)).is_some());
    if !recording {
        return work();
    }
    let began = Instant::now();
    let done = work();
    let took = began.elapsed();
    FRAME.with_borrow_mut(|f| {
        let Some(f) = f else { return };
        let inner = f.open.pop().unwrap_or_default();
        *f.costs.entry((pane.clone(), kind)).or_default() += took.saturating_sub(inner);
        if let Some(parent) = f.open.last_mut() {
            *parent += took;
        }
    });
    done
}

/// Closes the frame: its panes, costliest first.
pub fn end_frame() -> Vec<PaneCost> {
    let Some(frame) = FRAME.with_borrow_mut(Option::take) else { return vec![] };
    let mut panes: HashMap<Rc<str>, PaneCost> = HashMap::new();
    for ((pane, kind), took) in frame.costs {
        let ms = took.as_secs_f64() * 1000.;
        let cost = panes.entry(pane.clone()).or_insert_with(|| PaneCost { pane: pane.to_string(), label: frame.labels.get(&*pane).cloned().unwrap_or_default(), ms: 0., kinds: vec![], other: 0. });
        cost.ms += ms;
        match kind {
            Some(kind) => cost.kinds.push((kind, ms)),
            None => cost.other += ms,
        }
    }
    let mut panes: Vec<PaneCost> = panes.into_values().collect();
    for p in &mut panes {
        p.kinds.sort_by(|a, b| b.1.total_cmp(&a.1));
    }
    panes.sort_by(|a, b| b.ms.total_cmp(&a.ms));
    panes
}

/// An element whose layout, prepaint and paint are charged to a pane and component. It takes its
/// child's layout node as its own, so it changes no layout and no element id.
pub struct Timed {
    pane: Rc<str>,
    kind: Option<&'static str>,
    child: AnyElement,
}

pub fn timed(pane: Rc<str>, kind: Option<&'static str>, child: AnyElement) -> AnyElement {
    if !open() {
        return child;
    }
    Timed { pane, kind, child }.into_any_element()
}

impl IntoElement for Timed {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Timed {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (span(&self.pane, self.kind, || self.child.request_layout(window, cx)), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        span(&self.pane, self.kind, || self.child.prepaint(window, cx));
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        span(&self.pane, self.kind, || self.child.paint(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_keeps_its_own_time_and_a_pane_sums_its_spans() {
        let pane: Rc<str> = "p1".into();
        let sleep = |ms| std::thread::sleep(Duration::from_millis(ms));
        span(&pane, None, || sleep(1));
        assert!(end_frame().is_empty(), "nothing is kept outside a frame");
        begin_frame();
        label("p1", "audio-player");
        let began = Instant::now();
        span(&pane, None, || {
            sleep(5);
            span(&pane, Some("Column"), || {
                sleep(5);
                span(&pane, Some("Canvas"), || sleep(30));
            });
        });
        let wall = began.elapsed().as_secs_f64() * 1000.;
        let panes = end_frame();
        let p = &panes[0];
        assert_eq!((p.pane.as_str(), p.label.as_str()), ("p1", "audio-player"));
        let ms = |kind| p.kinds.iter().find(|k| k.0 == kind).unwrap().1;
        assert!(ms("Canvas") >= 30. && ms("Column") >= 5. && p.other >= 5., "{p:?}");
        // Only a span's own time counts: spans that kept their children's would add up past the wall clock.
        assert!(p.ms <= wall, "{p:?} in {wall}");
        assert!((p.ms - p.other - p.kinds.iter().map(|k| k.1).sum::<f64>()).abs() < 0.001, "{p:?}");
        assert!(!open());
    }
}
