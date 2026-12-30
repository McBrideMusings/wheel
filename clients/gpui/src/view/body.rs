//! A pane's body drawn cached: an agent pane's as two views side by side (its conversation; its
//! request card, composer and status line) and a plugin page's as one (a plugin pane, a plugin's
//! whole-window view). A frame that changes nothing it shows (a
//! working arc turning, another pane's scroll, a terminal's output) replays it instead of laying it
//! out again. The window's frame and every pane's header still draw each frame.
use super::{Client, LABEL, Placed};
use gpui::{AnyElement, AnyView, AppContext as _, Context, Entity, IntoElement, Render, StyleRefinement, Styled as _, WeakEntity, Window, px};
use std::collections::{HashMap, HashSet};

pub struct PaneBody {
    client: WeakEntity<Client>,
    pane: String,
    part: Part,
    /// The room a chat's foot took at the bottom of its pane when it last drew.
    foot_h: f32,
}

/// What a body draws of its pane: a plugin page, or one half of a chat. The halves are two views
/// side by side, so an edit in the composer replays the conversation: GPUI replays no view inside
/// one that draws again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Page,
    /// The composer and everything above and under it that takes room from the conversation.
    Foot,
    /// The conversation, and what lies over the pane.
    Column,
}

impl Part {
    /// The scope this part of `pane` records what it draws into.
    pub fn scope(self, pane: &str) -> String {
        match self {
            Part::Page | Part::Foot => pane.to_owned(),
            Part::Column => format!("{pane}{COLUMN}"),
        }
    }
}
const COLUMN: &str = "/column";

/// The pane whose body records into `scope`.
pub fn scope_pane(scope: &str) -> &str {
    scope.strip_suffix(COLUMN).unwrap_or(scope)
}

/// One part of one pane.
type Key = (String, Part);

/// A chat's two cached views, `size` big together.
#[derive(Clone)]
pub struct ChatView {
    foot: Entity<PaneBody>,
    column: Entity<PaneBody>,
    size: (f32, f32),
}

impl ChatView {
    /// The foot is placed first and the conversation takes the room it leaves.
    pub fn element(self) -> AnyElement {
        let (w, h) = self.size;
        let place = move |view: &Entity<PaneBody>, h: f32, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut gpui::App| {
            let mut style = StyleRefinement::default();
            style.size.width = Some(px(w).into());
            style.size.height = Some(px(h).into());
            let mut el = super::cached::cached(view, style, cx).into_any_element();
            el.prepaint_as_root(at, gpui::size(px(w), px(h)).into(), window, cx);
            el
        };
        gpui::canvas(move |bounds, window, cx| {
            let foot = place(&self.foot, h, bounds.origin, window, cx);
            let left = (h - LABEL - self.foot.read(cx).foot_h).max(1.);
            // Last, so what lies over the pane is over the foot too.
            let column = place(&self.column, left, bounds.origin + gpui::point(px(0.), px(LABEL)), window, cx);
            [foot, column]
        }, |_, parts, window, cx| {
            for mut part in parts {
                part.paint(window, cx);
            }
        }).flex_none().w(px(w)).h(px(h)).into_any_element()
    }
}

impl Render for PaneBody {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (pane, part) = (self.pane.clone(), self.part);
        let (body, foot_h) = self.client.update(cx, |client, cx| client.draw_body(&pane, part, window, cx)).unwrap_or_else(|_| (gpui::div(), 0.));
        self.foot_h = foot_h;
        body
    }
}

/// The bodies a window has made, by pane, and how many times each has drawn.
#[derive(Default)]
pub struct Bodies {
    views: HashMap<Key, Entity<PaneBody>>,
    /// Where each chat's pane is placed this frame, read when it draws.
    pub placed: HashMap<String, Placed>,
    /// How many times each body has drawn, by its scope.
    pub draws: HashMap<String, u64>,
    /// The bodies this frame drew or replayed.
    seen: HashSet<Key>,
    /// The size of each plugin page.
    pub pages: HashMap<String, (f32, f32)>,
    /// The bodies each body made as it last drew (an AgentChat embed's), which live while it replays.
    inner: HashMap<Key, HashSet<Key>>,
    /// The bodies drawing now, innermost last.
    drawing: Vec<Key>,
    /// The pages whose own state changed since they drew: each draws uncached on the window's
    /// next frame. A notify of a cached view alone does not make GPUI draw it again here (a
    /// cached child notified, then the window drawn, replays it), so a page is not left to one.
    stale: HashSet<String>,
}

impl Bodies {
    /// The views of the chat in `p`, made on its first frame.
    pub fn chat(&mut self, p: &Placed, size: (f32, f32), cx: &mut Context<Client>) -> ChatView {
        self.placed.insert(p.leaf.id.clone(), p.clone());
        let mut view = |part| self.body(&p.leaf.id, part, cx).0;
        ChatView { foot: view(Part::Foot), column: view(Part::Column), size }
    }
    /// The room the foot of `pane`'s chat took when it last drew.
    pub fn foot_h(&self, pane: &str, cx: &gpui::App) -> f32 {
        self.views.get(&(pane.to_owned(), Part::Foot)).map_or(0., |v| v.read(cx).foot_h)
    }
    /// The cached view for the plugin page `pane` shows `size` big, made on its first frame.
    pub fn page(&mut self, pane: &str, size: (f32, f32), cx: &mut Context<Client>) -> AnyElement {
        let (view, fresh) = self.body(pane, Part::Page, cx);
        self.pages.insert(pane.to_owned(), size);
        if fresh || self.stale.remove(pane) {
            // Uncached, and still laid out as its own root, so a slow frame charges this page's layout to it.
            let mut view = Some(AnyView::from(view));
            let lay_out = move |bounds: gpui::Bounds<gpui::Pixels>, window: &mut Window, cx: &mut gpui::App| {
                let mut page = view.take().map(IntoElement::into_any_element)?;
                page.layout_as_root(bounds.size.into(), window, cx);
                page.prepaint_at(bounds.origin, window, cx);
                Some(page)
            };
            return gpui::canvas(lay_out, |_, page, window, cx| {
                if let Some(mut page) = page {
                    page.paint(window, cx);
                }
            }).flex_none().w(px(size.0)).h(px(size.1)).into_any_element();
        }
        // Drawn at a new size, it draws again by its bounds.
        let mut style = StyleRefinement::default();
        style.size.width = Some(px(size.0).into());
        style.size.height = Some(px(size.1).into());
        super::cached::cached(&view, style, cx).into_any_element()
    }
    /// `part` of `pane`, uncached, and whether it is new.
    fn body(&mut self, pane: &str, part: Part, cx: &mut Context<Client>) -> (Entity<PaneBody>, bool) {
        let key = (pane.to_owned(), part);
        if let Some(outer) = self.drawing.last() {
            self.inner.entry(outer.clone()).or_default().insert(key.clone());
        }
        // A body replayed draws nothing, so the bodies it holds are kept as it last made them.
        self.seen.extend(self.inner.get(&key).into_iter().flatten().cloned());
        self.seen.insert(key.clone());
        let fresh = !self.views.contains_key(&key);
        let client = cx.weak_entity();
        let entity = self.views.entry(key).or_insert_with(|| {
            if part != Part::Column {
                wheel_gpui_core::applog::info(wheel_gpui_core::applog::area::UI, &format!("pane {pane}: body built ({})", if part == Part::Page { "page" } else { "chat" }));
            }
            let pane = pane.to_owned();
            cx.new(|_| PaneBody { client, pane, part, foot_h: 0. })
        });
        (entity.clone(), fresh)
    }
    /// Page `pane` draws again on the next frame: something drawn inside it changed.
    pub fn redraw_page(&mut self, pane: &str) {
        self.stale.insert(pane.to_owned());
    }
    /// Each part of a chat `chat` picks draws again on the next frame, and each page `page` names,
    /// with the body that holds it.
    pub fn mark(&mut self, chat: impl Fn(&Placed, Part) -> bool, page: impl Fn(&str) -> bool, cx: &mut gpui::App) {
        for (key, view) in &self.views {
            let (pane, part) = key;
            let marked = if *part == Part::Page {
                let changed = page(pane);
                if changed {
                    self.stale.insert(pane.clone());
                }
                changed
            } else {
                self.placed.get(pane).is_none_or(|p| chat(p, *part)) || self.inner.get(key).is_some_and(|held| held.iter().any(|(p, part)| *part == Part::Page && page(p)))
            };
            if marked {
                view.update(cx, |_, cx| cx.notify());
            }
        }
    }
    /// `part` of `pane` starts drawing: the bodies it makes until `drew` are its own.
    pub fn drawing(&mut self, pane: &str, part: Part) {
        let key = (pane.to_owned(), part);
        self.inner.remove(&key);
        self.drawing.push(key);
    }
    /// The body drawing now is done.
    pub fn drew(&mut self) {
        let Some((pane, part)) = self.drawing.pop() else { return };
        *self.draws.entry(part.scope(&pane)).or_default() += 1;
    }
    pub fn begin_frame(&mut self) {
        self.seen.clear();
    }
    /// Drop the bodies this frame no longer draws, and return the panes it does.
    pub fn end_frame(&mut self) -> HashSet<String> {
        let seen = std::mem::take(&mut self.seen);
        self.views.retain(|key, _| seen.contains(key));
        self.inner.retain(|key, _| seen.contains(key));
        let drawn = |part: Part| seen.iter().filter(move |k| k.1 == part).map(|k| k.0.as_str()).collect::<HashSet<_>>();
        let (pages, chats) = (drawn(Part::Page), drawn(Part::Foot));
        self.pages.retain(|pane, _| pages.contains(pane.as_str()));
        self.stale.retain(|pane| pages.contains(pane.as_str()));
        self.placed.retain(|pane, _| chats.contains(pane.as_str()));
        pages.union(&chats).map(|p| (*p).to_owned()).collect()
    }
}

