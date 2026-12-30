//! The sidebar as a view of its own, drawn cached. A hover highlight dirties only the view the
//! hovered element sits in, so with the sidebar apart a hover over its rows lays out, prepaints and
//! paints the sidebar and replays everything else, where it once drew the whole window. Every
//! notify of the `Client` dirties it too, so it never shows older state than the window does.
use super::Client;
use gpui::{AnyView, AppContext as _, Context, Entity, IntoElement, Render, Styled as _, StyleRefinement, Subscription, WeakEntity, Window, px};

pub struct SidebarView {
    client: WeakEntity<Client>,
}

impl Render for SidebarView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.client.update(cx, |client, cx| client.sidebar_element(cx)).unwrap_or_else(|_| gpui::div())
    }
}

thread_local! {
    /// Every window's sidebar view, to dirty when something the sidebar reads outside the client changes.
    static VIEWS: std::cell::RefCell<Vec<WeakEntity<SidebarView>>> = Default::default();
}

/// Dirty every sidebar view: the directory (spaces, agents) changed, and it lives outside the
/// client, so no notify of the client says so.
pub fn dirty_all(cx: &mut gpui::App) {
    let views: Vec<_> = VIEWS.with(|v| {
        let mut v = v.borrow_mut();
        v.retain(|w| w.upgrade().is_some());
        v.clone()
    });
    for view in views {
        view.update(cx, |_, cx| cx.notify()).ok();
    }
}

/// The sidebar's view and the subscription that dirties it whenever the client does.
pub struct Sidebar {
    view: Entity<SidebarView>,
    _follows_client: Subscription,
}

impl Client {
    /// Draw the sidebar again on the next frame, without a notify of the client.
    pub(super) fn redraw_sidebar(&self, cx: &mut Context<Self>) {
        if let Some(sidebar) = &self.sidebar_view {
            sidebar.view.update(cx, |_, cx| cx.notify());
        }
    }
    /// The sidebar's cached view, placed where `sidebar_rect` says.
    pub(super) fn sidebar_cached(&mut self, cx: &mut Context<Self>) -> AnyView {
        let r = self.sidebar_rect();
        let sidebar = self.sidebar_view.get_or_insert_with(|| {
            let weak = cx.weak_entity();
            let view = cx.new(|_| SidebarView { client: weak });
            VIEWS.with(|v| v.borrow_mut().push(view.downgrade()));
            let followed = view.clone();
            let client = cx.entity();
            let _follows_client = cx.observe(&client, move |_, _, cx| followed.update(cx, |_, cx| cx.notify()));
            Sidebar { view, _follows_client }
        });
        let mut style = StyleRefinement::default();
        style = style.absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h));
        super::cached::cached(&sidebar.view, style, cx)
    }
}
