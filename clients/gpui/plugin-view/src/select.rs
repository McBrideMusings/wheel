//! Text selection over a plugin pane's page: every string the page draws can be dragged over and
//! copied, unless a `textSelection = false` modifier on it or above it says otherwise.
use crate::prelude::*;
use gpui::{DispatchPhase, Hitbox, HitboxBehavior, SharedString, WeakEntity};
use serde_json::Value as Json;
use wheel_luau::tree::{ViewNode, ancestors};

/// One end of a selection: a text by its key, and a byte offset into it.
#[derive(Clone, Debug, PartialEq)]
pub struct At {
    pub key: String,
    pub offset: usize,
}

/// One text as the last frame drew it.
#[derive(Clone)]
struct Drawn {
    key: String,
    text: SharedString,
    layout: TextLayout,
    hitbox: Hitbox,
    /// Whether a press on it starts a selection: not where a drag belongs to the page.
    starts: bool,
    /// Copied straight after the text before it, with no space.
    tight: bool,
}

/// One text in reading order, kept while a selection lasts so a copy has the rows a list scrolled away.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub key: String,
    pub text: SharedString,
    /// Drawn on the same line as the text before it.
    pub joins: bool,
    /// Joined with no space, as a date's digits are.
    pub tight: bool,
}

#[derive(Default)]
struct State {
    drawn: Vec<Drawn>,
    known: Vec<Known>,
    /// Each known text's place, so a frame's highlights do not search the list once per text.
    places: HashMap<String, usize>,
    /// Where the press landed and where the pointer is now.
    ends: Option<(At, At)>,
    dragging: bool,
    /// Where the press landed, until the pointer has moved far enough to be a drag.
    press: Option<Point<Pixels>>,
}

/// A pane's selection, on its host.
#[derive(Default)]
pub struct Selecting(Rc<RefCell<State>>);

/// Adds what a frame drew to the reading order: each new key goes after the one drawn before it.
pub fn merge(known: &mut Vec<Known>, frame: &[Known]) {
    let mut after = None;
    for (i, item) in frame.iter().enumerate() {
        match known.iter().position(|k| k.key == item.key) {
            Some(p) => {
                known[p].text = item.text.clone();
                if i > 0 {
                    known[p].joins = item.joins;
                    known[p].tight = item.tight;
                }
                after = Some(p);
            }
            None => {
                // A frame's first text that is new goes before the first of the frame already known.
                let p = match after {
                    Some(a) => a + 1,
                    None => frame[i..].iter().find_map(|f| known.iter().position(|k| k.key == f.key)).unwrap_or(known.len()),
                };
                known.insert(p, item.clone());
                after = Some(p);
            }
        }
    }
}

fn index(known: &[Known], at: &At) -> Option<usize> {
    known.iter().position(|k| k.key == at.key)
}

/// The two ends in reading order, as (text index, offset).
fn ordered(known: &[Known], ends: &(At, At)) -> Option<((usize, usize), (usize, usize))> {
    let a = (index(known, &ends.0)?, ends.0.offset);
    let b = (index(known, &ends.1)?, ends.1.offset);
    (a != b).then(|| (a.min(b), a.max(b)))
}

/// Whether the pointer has left the press by more than GPUI's own drag threshold, so a click that
/// shakes stays a click.
fn is_drag(from: Point<Pixels>, to: Point<Pixels>) -> bool {
    let d = to - from;
    f32::from(d.x).hypot(f32::from(d.y)) > 2.
}

fn boundary(text: &str, mut i: usize) -> usize {
    i = i.min(text.len());
    while !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// The bytes of the text at `i` that lie between the ends.
fn slice(range: ((usize, usize), (usize, usize)), i: usize, text: &str) -> Option<Range<usize>> {
    let ((first, from), (last, to)) = range;
    if i < first || i > last {
        return None;
    }
    let start = if i == first { boundary(text, from) } else { 0 };
    let end = if i == last { boundary(text, to) } else { text.len() };
    (start < end).then_some(start..end)
}

/// The selected text: texts of one line joined by a space, lines by a newline.
pub fn copied(known: &[Known], ends: &(At, At)) -> Option<String> {
    let range = ordered(known, ends)?;
    let mut out = String::new();
    for (i, k) in known.iter().enumerate() {
        if let Some(r) = slice(range, i, &k.text) {
            if !out.is_empty() {
                match (k.joins, k.tight) {
                    (true, true) => {}
                    (true, false) => out.push(' '),
                    (false, _) => out.push('\n'),
                }
            }
            out.push_str(&k.text[r]);
        }
    }
    (!out.is_empty()).then_some(out)
}

impl State {
    fn settle(&mut self) {
        let mut frame: Vec<Known> = vec![];
        let mut above: Option<gpui::Bounds<Pixels>> = None;
        for d in &self.drawn {
            let b = d.layout.bounds();
            let joins = above.is_some_and(|a| b.top() < a.bottom() && a.top() < b.bottom() && b.left() >= a.left());
            above = Some(b);
            frame.push(Known { key: d.key.clone(), text: d.text.clone(), joins, tight: d.tight });
        }
        if self.known == frame {
            return;
        }
        if self.ends.is_some() {
            merge(&mut self.known, &frame);
        } else {
            self.known = frame;
        }
        self.place();
    }

    fn place(&mut self) {
        self.places = self.known.iter().enumerate().map(|(i, k)| (k.key.clone(), i)).collect();
    }

    /// The place under `point`: in the text whose box holds it, else the end of the last text
    /// before it, else the start of the first.
    fn at(&self, point: Point<Pixels>) -> Option<At> {
        // Where one text is drawn over another, the later one is on top.
        if let Some(d) = self.drawn.iter().rev().find(|d| d.layout.bounds().contains(&point)) {
            let offset = d.layout.index_for_position(point).unwrap_or_else(|i| i);
            return Some(At { key: d.key.clone(), offset: offset.min(d.text.len()) });
        }
        let mut before: Option<&Drawn> = None;
        for d in &self.drawn {
            let b = d.layout.bounds();
            if b.bottom() <= point.y || (b.top() <= point.y && b.right() <= point.x) {
                before = Some(d);
            }
        }
        match before {
            Some(d) => Some(At { key: d.key.clone(), offset: d.text.len() }),
            None => self.drawn.first().map(|d| At { key: d.key.clone(), offset: 0 }),
        }
    }
}

impl Selecting {
    /// A frame begins: what the last one drew joins the reading order.
    pub fn begin(&self) {
        let mut s = self.0.borrow_mut();
        s.settle();
        s.drawn.clear();
    }

    pub fn selected_text(&self) -> Option<String> {
        let mut s = self.0.borrow_mut();
        s.settle();
        copied(&s.known, s.ends.as_ref()?)
    }

    /// A settled selection over `texts` (key, text), from byte `from` of the first to `to` of the last,
    /// for a test that draws no page.
    pub fn hold(&self, texts: &[(&str, &str)], from: usize, to: usize) {
        let mut s = self.0.borrow_mut();
        s.known = texts.iter().map(|(k, t)| Known { key: (*k).to_owned(), text: (*t).to_owned().into(), joins: false, tight: false }).collect();
        let end = |i: usize, offset| At { key: s.known[i].key.clone(), offset };
        s.ends = Some((end(0, from), end(s.known.len() - 1, to)));
        s.place();
    }

    /// Where the text holding `words` lies, for a check's drag.
    pub fn bounds_of(&self, words: &str) -> Option<gpui::Bounds<Pixels>> {
        self.0.borrow().drawn.iter().find(|d| d.text.contains(words)).map(|d| d.layout.bounds())
    }

    fn highlight(&self, key: &str, text: &str) -> Option<Range<usize>> {
        let s = self.0.borrow();
        let (a, b) = s.ends.as_ref()?;
        let place = |at: &At| Some((*s.places.get(&at.key)?, at.offset));
        let (a, b) = (place(a)?, place(b)?);
        slice((a.min(b), a.max(b)), *s.places.get(key)?, text).filter(|_| a != b)
    }
}

/// Whether node `n`'s text can be selected (`textSelection`, the nearest one wins), whether a press
/// on it may start a selection, and whether a click on it does something.
fn traits(draw_tree: &wheel_luau::tree::ViewTree, n: &ViewNode) -> (bool, bool, bool) {
    let (mut selectable, mut starts, mut clicks) = (None, true, false);
    for node in std::iter::once(n).chain(ancestors(&n.id).filter_map(|id| draw_tree.node(id))) {
        clicks |= matches!(node.component.as_str(), "Button" | "Link" | "CheckBox" | "Menu" | "Tabs" | "ChoicePicker");
        for m in node.modifiers() {
            if let Some(on) = m.get("textSelection").and_then(Json::as_bool) {
                selectable.get_or_insert(on);
            }
            clicks |= m.contains_key("onTapGesture");
            let drag = ["gesture", "simultaneousGesture", "highPriorityGesture"].iter().any(|g| m.get(*g).and_then(|v| v.get("DragGesture")).is_some());
            starts &= !drag && !m.contains_key("draggable");
        }
    }
    (selectable.unwrap_or(true), starts, clicks)
}

impl<C: PluginClient> Draw<'_, C> {
    /// `text` of node `n` (`part` names it among the node's texts), selectable.
    pub(crate) fn words(&self, n: &ViewNode, part: &str, text: impl Into<SharedString>) -> gpui::Div {
        self.words_as(n, part, text.into(), vec![], true, |styled| styled.into_any_element())
    }

    /// As `words`, styled by `highlights` and drawn by `draw`. `starts = false` where a drag on the
    /// text already means something else.
    pub(crate) fn words_as(&self, n: &ViewNode, part: &str, text: SharedString, highlights: Vec<(Range<usize>, HighlightStyle)>, starts: bool, draw: impl FnOnce(StyledText) -> gpui::AnyElement) -> gpui::Div {
        let (selectable, free, clicks) = traits(self.tree, n);
        self.selectable_text(format!("{}#{part}", n.id), text, highlights, selectable, starts && free, clicks, false, draw)
    }

    /// A date field's digits or separator: copied with no space before it.
    pub(crate) fn tight_words(&self, n: &ViewNode, part: &str, text: impl Into<SharedString>, tight: bool) -> gpui::Div {
        let (selectable, starts, clicks) = traits(self.tree, n);
        self.selectable_text(format!("{}#{part}", n.id), text.into(), vec![], selectable, starts, clicks, tight, |styled| styled.into_any_element())
    }

    /// The label of a button the page itself draws, such as a Canvas's zoom buttons.
    pub(crate) fn button_words(&self, n: &ViewNode, part: &str, text: impl Into<SharedString>) -> gpui::Div {
        let (selectable, starts, _) = traits(self.tree, n);
        self.selectable_text(format!("{}#{part}", n.id), text.into(), vec![], selectable, starts, true, false, |styled| styled.into_any_element())
    }

    /// Text no node of the tree holds, such as the script's error.
    pub(crate) fn page_words(&self, key: &str, text: impl Into<SharedString>) -> gpui::Div {
        self.selectable_text(key.to_owned(), text.into(), vec![], true, true, false, false, |styled| styled.into_any_element())
    }

    #[allow(clippy::too_many_arguments)]
    fn selectable_text(&self, key: String, text: SharedString, highlights: Vec<(Range<usize>, HighlightStyle)>, selectable: bool, starts: bool, clicks: bool, tight: bool, draw: impl FnOnce(StyledText) -> gpui::AnyElement) -> gpui::Div {
        let selected = selectable.then(|| self.host.select.highlight(&key, &text)).flatten();
        let highlights = match selected {
            Some(r) => {
                let lit = HighlightStyle { background_color: Some(rgba((ACCENT << 8) | 0x66).into()), ..Default::default() };
                gpui::combine_highlights(highlights, [(r, lit)]).collect()
            }
            None => highlights,
        };
        let styled = StyledText::new(text.clone()).with_highlights(highlights);
        let layout = styled.layout().clone();
        let d = div().relative().child(draw(styled));
        if !selectable {
            return d;
        }
        let state = self.host.select.0.clone();
        d.when(starts && !clicks, |d| d.cursor_text()).child(
            canvas(
                move |bounds, window, _| {
                    let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                    let mut s = state.borrow_mut();
                    let drawn = Drawn { key, text, layout, hitbox, starts, tight };
                    // A list may prepaint a row twice in one frame.
                    match s.drawn.iter_mut().find(|d| d.key == drawn.key) {
                        Some(old) => *old = drawn,
                        None => s.drawn.push(drawn),
                    }
                },
                |_, _, _, _| (),
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }
}

/// The pane's pointer handlers. They hear every press in the window: one on the pane's text starts
/// a selection, any other drops it.
pub fn pointer<C: PluginClient>(pane: &str, selecting: &Selecting, client: WeakEntity<C>) -> impl gpui::IntoElement {
    let (pane, state) = (pane.to_owned(), selecting.0.clone());
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            let redraw = {
                let (pane, client) = (pane.clone(), client.clone());
                move |cx: &mut App| {
                    client
                        .update(cx, |this, cx| {
                            this.plugins_mut().mark(&pane);
                            cx.notify();
                        })
                        .ok();
                }
            };
            window.on_mouse_event({
                let (state, redraw, pane, client) = (state.clone(), redraw.clone(), pane.clone(), client.clone());
                move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                        return;
                    }
                    let mut s = state.borrow_mut();
                    let had = s.ends.take().is_some();
                    // A finger drag scrolls on the iPhone, so it selects nothing there.
                    let on_text = !cfg!(target_os = "ios") && s.drawn.iter().any(|d| d.starts && d.hitbox.is_hovered(window));
                    if on_text {
                        s.settle();
                        s.ends = s.at(e.position).map(|at| (at.clone(), at));
                    }
                    s.dragging = s.ends.is_some();
                    s.press = s.ends.as_ref().map(|_| e.position);
                    let began = s.dragging;
                    drop(s);
                    if began {
                        client.update(cx, |this, _| this.plugin_selecting(&pane)).ok();
                    }
                    if had || began {
                        redraw(cx);
                    }
                }
            });
            window.on_mouse_event({
                let (state, redraw) = (state.clone(), redraw.clone());
                move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let mut s = state.borrow_mut();
                    if !s.dragging || e.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    if s.press.is_some_and(|p| !is_drag(p, e.position)) {
                        return;
                    }
                    s.press = None;
                    s.settle();
                    let Some(at) = s.at(e.position) else { return };
                    let Some(ends) = s.ends.as_mut() else { return };
                    if ends.1 == at {
                        return;
                    }
                    ends.1 = at;
                    drop(s);
                    redraw(cx);
                }
            });
            window.on_mouse_event({
                let state = state.clone();
                move |e: &MouseUpEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                        return;
                    }
                    let mut s = state.borrow_mut();
                    if std::mem::take(&mut s.dragging) {
                        // A drag that selected text is not also a click on what holds it.
                        if s.ends.as_ref().is_some_and(|(a, b)| a != b) {
                            cx.stop_propagation();
                        } else {
                            s.ends = None;
                        }
                    }
                }
            });
        },
    )
    .absolute()
    .size_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(rows: &[(&str, &str, bool)]) -> Vec<Known> {
        rows.iter().map(|(k, t, joins)| Known { key: (*k).into(), text: (*t).to_owned().into(), joins: *joins, tight: false }).collect()
    }

    fn at(key: &str, offset: usize) -> At {
        At { key: key.into(), offset }
    }

    #[test]
    fn a_copy_joins_one_line_with_a_space_and_lines_with_a_newline() {
        let k = known(&[("a", "clip.mp4", false), ("b", "0:12", true), ("c", "next é", false)]);
        assert_eq!(copied(&k, &(at("a", 0), at("c", 6))).as_deref(), Some("clip.mp4 0:12\nnext "));
        // Dragged backwards, from inside one text to inside another.
        assert_eq!(copied(&k, &(at("b", 2), at("a", 5))).as_deref(), Some("mp4 0:"));
        assert_eq!(copied(&k, &(at("a", 3), at("a", 3))), None);
    }

    #[test]
    fn a_dates_parts_are_copied_with_no_space_between_them() {
        let mut k = known(&[("m", "12", false), ("s", "/", true), ("d", "22", true)]);
        k[1].tight = true;
        k[2].tight = true;
        assert_eq!(copied(&k, &(at("m", 0), at("d", 2))).as_deref(), Some("12/22"));
    }

    #[test]
    fn a_click_that_shakes_is_not_a_drag() {
        let from = gpui::point(px(10.), px(10.));
        assert!(!is_drag(from, gpui::point(px(11.), px(11.))) && is_drag(from, gpui::point(px(13.), px(10.))));
    }

    #[test]
    fn rows_scrolled_away_stay_in_reading_order() {
        let mut k = known(&[("r1", "one", false), ("r2", "two", false)]);
        merge(&mut k, &known(&[("r2", "two", false), ("r3", "three", false)]));
        merge(&mut k, &known(&[("r0", "zero", false), ("r1", "one", false)]));
        assert_eq!(k.iter().map(|k| k.key.as_str()).collect::<Vec<_>>(), ["r0", "r1", "r2", "r3"]);
    }
}
