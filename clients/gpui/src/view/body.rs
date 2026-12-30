//! A pane's body as a view of its own, drawn cached: an agent pane's (its transcript, request card,
//! composer and status line) and a plugin page's (a plugin pane, a plugin's
//! whole-window view). A frame that changes nothing it shows (a
//! working arc turning, another pane's scroll, a terminal's output) replays it instead of laying it
//! out again. The window's frame and every pane's header still draw each frame.
use super::{Client, Placed};
use gpui::{AnyElement, AnyView, AppContext as _, Context, Entity, IntoElement, Render, StyleRefinement, Styled as _, WeakEntity, Window, px};
use std::collections::{HashMap, HashSet};

pub struct PaneBody {
    client: WeakEntity<Client>,
    pane: String,
}

impl Render for PaneBody {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = self.pane.clone();
        self.client
            .update(cx, |client, cx| client.draw_body(&pane, window, cx))
            .unwrap_or_else(|_| gpui::div())
    }
}

/// The bodies a window has made, by pane, and how many times each has drawn.
#[derive(Default)]
pub struct Bodies {
    views: HashMap<String, Entity<PaneBody>>,
    /// Where each body's pane is placed this frame, read when the body draws.
    pub placed: HashMap<String, Placed>,
    /// Each body's composer height when it last drew: the pane's selection band ends above it.
    pub composer_h: HashMap<String, f32>,
    pub draws: HashMap<String, u64>,
    /// The panes whose bodies this frame drew or replayed.
    seen: HashSet<String>,
    /// The bodies that show a plugin page, with the page's size; every other body is an agent pane's.
    pub pages: HashMap<String, (f32, f32)>,
    /// The bodies each body made as it last drew (an AgentChat embed's), which live while it replays.
    inner: HashMap<String, HashSet<String>>,
    /// The bodies drawing now, innermost last.
    drawing: Vec<String>,
    /// The pages whose own state changed since they drew: each draws uncached on the window's
    /// next frame. A notify of a cached view alone does not make GPUI draw it again here (a
    /// cached child notified, then the window drawn, replays it), so a page is not left to one.
    stale: HashSet<String>,
}

impl Bodies {
    /// The cached view for `p`'s agent body, made on its first frame.
    pub fn view(&mut self, p: &Placed, inner: (f32, f32), cx: &mut Context<Client>) -> AnyView {
        self.placed.insert(p.leaf.id.clone(), p.clone());
        let (view, style, _) = self.body(&p.leaf.id, None, inner, cx);
        super::cached::cached(&view, style, cx)
    }
    /// The cached view for the plugin page `pane` shows `size` big, made on its first frame.
    pub fn page(&mut self, pane: &str, size: (f32, f32), cx: &mut Context<Client>) -> AnyElement {
        let (view, style, fresh) = self.body(pane, Some(size), size, cx);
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
        super::cached::cached(&view, style, cx).into_any_element()
    }
    /// `pane`'s body view, uncached, the style its cached view takes, and whether it is new or turned between chat and page.
    fn body(&mut self, pane: &str, page: Option<(f32, f32)>, inner: (f32, f32), cx: &mut Context<Client>) -> (Entity<PaneBody>, StyleRefinement, bool) {
        self.seen.insert(pane.to_owned());
        if let Some(outer) = self.drawing.last() {
            self.inner.entry(outer.clone()).or_default().insert(pane.to_owned());
        }
        // A body replayed draws nothing, so the bodies it holds are kept as it last made them.
        self.seen.extend(self.inner.get(pane).into_iter().flatten().cloned());
        let client = cx.weak_entity();
        let entity = self.views.entry(pane.to_owned()).or_insert_with(|| {
            wheel_gpui_core::applog::info(wheel_gpui_core::applog::area::UI, &format!("pane {pane}: body built ({})", if page.is_some() { "page" } else { "chat" }));
            let pane = pane.to_owned();
            cx.new(|_| PaneBody { client, pane })
        });
        // A pane that turns between its chat and its page draws again; a page drawn at a new size does too, by its bounds.
        let same_kind = match page {
            Some(size) => self.pages.insert(pane.to_owned(), size).is_some(),
            None => self.pages.remove(pane).is_none(),
        };
        if !same_kind {
            entity.update(cx, |_, cx| cx.notify());
        }
        let mut style = StyleRefinement::default();
        style.size.width = Some(px(inner.0).into());
        style.size.height = Some(px(inner.1).into());
        (entity.clone(), style, !same_kind)
    }
    /// Page `pane` draws again on the next frame: something drawn inside it changed.
    pub fn redraw_page(&mut self, pane: &str) {
        self.stale.insert(pane.to_owned());
    }
    /// Each chat `chat` picks draws again on the next frame, and each page `page` names, with the
    /// chat that holds it.
    pub fn mark(&mut self, chat: impl Fn(&Placed) -> bool, page: impl Fn(&str) -> bool, cx: &mut gpui::App) {
        for (pane, view) in &self.views {
            let marked = if self.pages.contains_key(pane) {
                let changed = page(pane);
                if changed {
                    self.stale.insert(pane.clone());
                }
                changed
            } else {
                self.placed.get(pane).is_none_or(&chat) || self.inner.get(pane).is_some_and(|held| held.iter().any(|p| self.pages.contains_key(p) && page(p)))
            };
            if marked {
                view.update(cx, |_, cx| cx.notify());
            }
        }
    }
    /// Body `pane` starts drawing: the bodies it makes until `drew` are its own.
    pub fn drawing(&mut self, pane: &str) {
        self.inner.remove(pane);
        self.drawing.push(pane.to_owned());
    }
    pub fn drew(&mut self) {
        self.drawing.pop();
    }
    pub fn begin_frame(&mut self) {
        self.seen.clear();
    }
    /// Drop the bodies of panes this frame no longer draws, and return the panes it does.
    pub fn end_frame(&mut self) -> HashSet<String> {
        let drawn = std::mem::take(&mut self.seen);
        self.keep(&drawn);
        drawn
    }
    fn keep(&mut self, drawn: &HashSet<String>) {
        self.views.retain(|pane, _| drawn.contains(pane));
        self.placed.retain(|pane, _| drawn.contains(pane));
        self.composer_h.retain(|pane, _| drawn.contains(pane));
        self.pages.retain(|pane, _| drawn.contains(pane));
        self.inner.retain(|pane, _| drawn.contains(pane));
        self.stale.retain(|pane| drawn.contains(pane));
    }
}

