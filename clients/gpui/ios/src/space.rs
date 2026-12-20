//! A space's pages: one pane per page, the grid's panes then each popped tree's, a horizontal swipe
//! moving between them. A header with Back and the pane's name sits over the page, the pane pill
//! (a tile per page) floats along the bottom. Drawn as `apple/iOS/Sources/SpaceCarousel.swift` and
//! `PanePill.swift` draw them.
use crate::app::{Phone, Route, plugin_key};
use gpui::{Context, FontWeight, prelude::FluentBuilder as _, InteractiveElement as _, ParentElement as _, ScrollDelta, ScrollWheelEvent, StatefulInteractiveElement as _, Styled as _, TouchPhase, Window, div, px, rgb};
use wheel_gpui_core::{header, layout::Leaf, racks};
use wheel_plugin_view::DrawActions as _;
use wheel_proto::PaneStatus;

/// Racks.Chat and Racks.Pill (HANDOFF.md §4.1).
const HEADER_CONTROL: f32 = 44.;
const HEADER_SIDE: f32 = 14.;
const GAP: f32 = 10.;
const GAP_SMALL: f32 = 8.;
const PILL_H: f32 = 36.;
const PILL_ITEM_W: f32 = 40.;
const PILL_ITEM_H: f32 = 28.;
const PILL_ITEM_GAP: f32 = 2.;
const PILL_INSET: f32 = 3.;
const PILL_BOTTOM: f32 = 30.;
const PILL_DOT: f32 = 6.;
/// The round + right of the pill: its gap and its symbol's size (Racks.Pill.plusGap, plus).
const PILL_PLUS_GAP: f32 = 8.;
const PILL_PLUS: f32 = 14.;
const PILL_SYMBOL: f32 = 14.;
/// The header pill: each icon's box and the pill's ends (Racks.Chat.headerInner*, headerPill*).
const PILL_INNER: f32 = 38.;
const PILL_INNER_W: f32 = 40.;
const PILL_LEADING: f32 = 4.;
const PILL_TRAILING: f32 = 2.;
/// Room the pane pill takes along the bottom, over the safe area: the pill and its margins.
pub const PILL_ZONE: f32 = PILL_H + PILL_BOTTOM - 20. + 8.;

/// The page header's height under a top safe area of `top`.
pub fn header_height(top: f32) -> f32 {
    top + HEADER_CONTROL + 2. * GAP + 1.
}

/// Whether the software keyboard is up: it then sets the bottom inset, far past the home indicator's.
pub fn keyboard_up(window: &Window) -> bool {
    window.safe_area_insets().bottom.as_f32() > 100.
}

/// The share of the screen's width a swipe must travel to move to the next page.
const TURN_SHARE: f32 = 0.22;

/// A horizontal swipe across the pages while it goes on.
#[derive(Clone, Copy, Debug, Default)]
pub struct Swipe {
    /// Points moved since the gesture began, positive to the right.
    pub dx: f32,
    pub dy: f32,
    /// The gesture is under way (from its start to its end; the momentum after it is ignored).
    pub live: bool,
}

/// What a pane is called on its page: the name a person or an agent gave it, the title its
/// program set, else its label.
pub fn pane_name(leaf: &Leaf) -> String {
    // An agent's conversation title names it; a shell's own title (its folder) does not.
    let title = leaf.title.clone().filter(|_| leaf.kind == "agent");
    leaf.name.clone().or(title).filter(|n| !n.is_empty()).unwrap_or_else(|| wheel_gpui_core::tray::title(leaf))
}

impl Phone {
    pub(crate) fn space_screen(&mut self, server: usize, space_id: &str, page: usize, window: &mut Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let safe = window.safe_area_insets();
        let viewport = window.viewport_size();
        let (w, h) = (viewport.width.as_f32(), viewport.height.as_f32());
        let Some(space) = self.remotes.get(server).and_then(|r| r.space(space_id)) else { return div().id("space") };
        let space_name = space.name.clone();
        let pages = Phone::pages(space);
        let tray = Phone::tray(space);
        let count = Phone::page_count(space);
        let on_tray = page == pages.len() && !tray.is_empty();
        let shown = self.page_leaf(space, page);
        let up = self.remotes[server].up;
        let header_h = header_height(safe.top.as_f32());
        // A browser on screen runs from the screen's top to its foot under its own toolbar, with no
        // header and no pane pill; the pages beside it keep the header's room as they slide past.
        let bleed = !self.panes_open && shown.as_ref().is_some_and(|l| l.kind == "browser");
        let top = if bleed { 0. } else { header_h };
        let body_h = h - top;
        let kept = if bleed { header_h } else { 0. };
        // A terminal page follows the system's light or dark appearance, as the SwiftUI app's does;
        // the rest of the app stays dark.
        let light = !matches!(window.appearance(), gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark);
        let page_bg = |leaf: Option<&Leaf>| if light && leaf.is_some_and(|l| l.kind == "terminal") { 0xFFFFFF } else { racks::BG_PANE };
        // The pages in a row, the shown one under the screen, moved by a swipe in progress or on
        // their way from the last one. A page further off than the next slides in beside the one left.
        let (at, from) = self.motion.pages(page);
        let far = (page as f32 - from as f32).abs().max(1.);
        let beside = if from < page { page.saturating_sub(1) } else { page + 1 };
        let drag = if self.swipe.live && self.swipe.dx.abs() > self.swipe.dy.abs() { self.swipe.dx } else { 0. };
        let offset = -(page as f32 + (at - page as f32) / far) * w + drag;
        let inset = if bleed { safe.top.as_f32() } else { 0. };
        let mut strip = div().absolute().top(px(top)).left(px(offset)).h(px(body_h)).w(px(w * count.max(1) as f32)).flex().flex_row();
        for slot in 0..count {
            let near = if self.motion.alone { slot == page } else { slot + 1 >= page && slot <= page + 1 };
            let i = if far > 1. && slot == beside { from } else { slot };
            let leaf = pages.get(i).cloned().or_else(|| self.page_leaf_by(server, space_id, i));
            let cell = div().w(px(w)).h(px(body_h)).flex_none().overflow_hidden();
            let pad = if leaf.as_ref().is_some_and(|l| l.kind == "browser") { 0. } else { kept };
            let body = match &leaf {
                _ if !near => div(),
                Some(leaf) => self.page_body(server, leaf, i == page, w, body_h - pad, inset, window, cx),
                None => self.tray_list(&tray, cx),
            };
            let cell = cell.pt(px(pad)).child(body);
            // A page's own fill, but none under a browser or web page, which shows through.
            strip = strip.child(if leaf.as_ref().is_some_and(is_web) { cell } else { cell.bg(rgb(page_bg(leaf.as_ref()))) });
        }
        let shown = shown.as_ref();
        // A launch's menu items run on the first page it shows (`WHEEL_IOS_MENU`).
        if let Some(leaf) = shown.filter(|_| !self.start_menu.is_empty()).cloned() {
            for item in std::mem::take(&mut self.start_menu) {
                self.run_item(server, &leaf.id, &item, window, cx);
            }
        }
        if self.panes_open {
            let list = self.panes_list(server, space_id, page, cx);
            return div()
                .id("space")
                .relative()
                .size_full()
                .bg(rgb(racks::BG_PANE))
                .child(div().absolute().top(px(header_h)).left_0().right_0().bottom_0().child(list))
                .child(self.list_header("Panes", &space_name, safe.top.as_f32(), Back::List, cx));
        }
        div()
            .id("space")
            .relative()
            .size_full()
            .overflow_hidden()
            .when(!shown.is_some_and(is_web), |d| d.bg(rgb(page_bg(shown))))
            .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, window, cx| this.swiped(e, window, cx)))
            .child(strip)
            .map(|d| match (on_tray, shown) {
                _ if bleed => d,
                (true, None) => d.child(self.list_header("Backgrounded panes", &space_name, safe.top.as_f32(), Back::Home, cx)),
                (true, Some(_)) => d.child(self.page_header(server, shown, &space_name, safe.top.as_f32(), up, page_bg(shown), Back::Tray, cx)),
                (false, _) => d.child(self.page_header(server, shown, &space_name, safe.top.as_f32(), up, page_bg(shown), Back::Home, cx)),
            })
            .when_not(keyboard_up(window) || bleed, |d| d.child(self.pane_pill(server, space_id, &pages, &tray, page, safe.bottom.as_f32(), cx)))
    }

    /// The pane page `page` of the space shows, when it has one (`page_leaf`).
    fn page_leaf_by(&self, server: usize, space: &str, page: usize) -> Option<Leaf> {
        self.page_leaf(self.remotes.get(server)?.space(space)?, page)
    }

    /// What a page draws: a plugin pane's page, or (until its slice lands) the pane's tile and kind.
    #[allow(clippy::too_many_arguments)] // two call sites; each is a distinct input of the page
    fn page_body(&mut self, server: usize, leaf: &Leaf, shown: bool, w: f32, h: f32, top: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        if leaf.kind == "browser" {
            return self.browser_page(server, leaf, shown, top, window, cx);
        }
        if leaf.kind == "web" {
            return self.web_page(server, leaf);
        }
        if leaf.kind == "files" {
            return self.files_page(server, leaf, h, window, cx);
        }
        if leaf.kind == "terminal" {
            return self.term_page(server, leaf.term.as_deref(), shown, window, cx);
        }
        if leaf.kind == "agent" {
            return self.agent_page(server, leaf.agent.as_deref(), h - self.term_bottom(window), window, cx);
        }
        if leaf.kind == "empty" {
            // Above the keyboard while it is up, above the pane pill while it is down.
            let bottom = self.term_bottom(window);
            return div().w_full().h(px(h - bottom)).child(self.picker_page(server, leaf, shown, window, cx));
        }
        if leaf.kind == "plugin" {
            let key = plugin_key(server, &leaf.id);
            let page = self.plugin_element(&key, w, h, window, cx);
            let loaded = self.plugins.get(&key).is_some_and(|h| h.pane.tree.root().is_some());
            return div().size_full().children(page).when_not(loaded, |d| d.child(div().p(px(16.)).text_color(rgb(racks::TEXT_SECONDARY)).child("Loading…")));
        }
        div().size_full().flex().flex_col().items_center().justify_center().gap(px(GAP))
            .child(self.tile_source().div(header::tile(leaf), 56., 14., 22., cx))
            .child(div().text_size(px(racks::size::ROW_TITLE)).text_color(rgb(racks::TEXT_PRIMARY)).child(pane_name(leaf)))
            .child(div().text_size(px(racks::size::CAPTION)).text_color(rgb(racks::TEXT_TERTIARY)).child(format!("{} pane", leaf.kind)))
    }

    /// A pan's step: a mostly horizontal one moves the pages with the finger, and its end turns
    /// the page when it went far enough.
    fn swiped(&mut self, e: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ScrollDelta::Pixels(d) = e.delta else { return };
        match e.touch_phase {
            TouchPhase::Started => self.swipe = crate::space::Swipe { dx: d.x.as_f32(), dy: d.y.as_f32(), live: true },
            TouchPhase::Moved if self.swipe.live => {
                self.swipe.dx += d.x.as_f32();
                self.swipe.dy += d.y.as_f32();
            }
            TouchPhase::Ended if self.swipe.live => {
                let Swipe { dx, dy, .. } = self.swipe;
                self.swipe = Swipe::default();
                let w = window.viewport_size().width.as_f32();
                if dx.abs() > dy.abs() {
                    self.motion.let_go(-dx / w);
                }
                if let Route::Space { server, space, page } = self.route.clone()
                    && dx.abs() > dy.abs()
                    && dx.abs() > w * TURN_SHARE
                {
                    let n = self.remotes.get(server).and_then(|r| r.space(&space)).map_or(0, Phone::page_count);
                    let to = if dx < 0. { (page + 1).min(n.saturating_sub(1)) } else { page.saturating_sub(1) };
                    if to != page {
                        log::info!("wheel-ios: swipe to page {to} of {space}");
                        return self.show(Route::Space { server, space, page: to }, cx);
                    }
                }
            }
            _ => return,
        }
        cx.notify();
    }

    /// The tray page's list (`BackgroundedPage`): a row per backgrounded pane, its tile and title;
    /// a tap opens the pane in place.
    fn tray_list(&self, tray: &[Leaf], cx: &mut Context<Self>) -> gpui::Div {
        let mut list = div().size_full().flex().flex_col().pt(px(4.));
        for leaf in tray {
            let id = leaf.id.clone();
            list = list.child(
                div().id(format!("tray row {}", leaf.id)).h(px(52.)).px(px(20.)).flex().flex_row().items_center().gap(px(12.))
                    .border_b(px(0.5)).border_color(rgb(racks::LINE_SEPARATOR))
                    .child(self.tile_source().div(header::tile(leaf), 26., 7., 11., cx))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(racks::size::ROW_TITLE)).text_color(rgb(racks::TEXT_PRIMARY)).child(pane_name(leaf)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        log::info!("wheel-ios: tray: open {id}");
                        this.tray_open = Some(id.clone());
                        this.report_view();
                        this.sync_plugins();
                        this.sync_agents();
                        cx.notify();
                    })),
            );
        }
        list
    }

    /// A list page's header: Back over a title and the space's name.
    fn list_header(&self, title: &str, space_name: &str, top: f32, to: Back, cx: &mut Context<Self>) -> gpui::Div {
        let control = |d: gpui::Stateful<gpui::Div>| d.bg(rgb(racks::SURFACE_CONTROL)).border(px(1.)).border_color(rgb(racks::LINE_HAIRLINE));
        let back = control(div().id("list back").flex_none().w(px(HEADER_CONTROL)).h(px(HEADER_CONTROL)).rounded_full().flex().items_center().justify_center())
            .child(self.symbol("chevron.left", 17., racks::TEXT_PRIMARY))
            .on_click(cx.listener(move |this, _, _, cx| this.go_back(to, cx)));
        let title = control(div().id("list title").flex_1().min_w_0().h(px(HEADER_CONTROL)).rounded_full().px(px(12.)).flex().flex_col().justify_center())
            .child(div().text_size(px(racks::size::HEADER_TITLE)).font_weight(FontWeight::SEMIBOLD).child(title.to_owned()))
            .child(div().text_size(px(racks::size::HEADER_SUBTITLE)).text_color(rgb(racks::TEXT_SECONDARY)).truncate().child(space_name.to_owned()));
        div().absolute().top_0().left_0().right_0().pt(px(top + GAP)).pb(px(GAP)).px(px(HEADER_SIDE)).bg(rgb(racks::BG_PANE))
            .border_b(px(1.)).border_color(rgb(racks::LINE_SEPARATOR))
            .flex().flex_row().items_center().gap(px(GAP_SMALL))
            .child(back)
            .child(title)
    }

    #[allow(clippy::too_many_arguments)] // one call site; each is a distinct input of the header
    fn page_header(&self, server: usize, shown: Option<&Leaf>, space_name: &str, top: f32, up: bool, bg: u32, to: Back, cx: &mut Context<Self>) -> gpui::Div {
        let control = |d: gpui::Stateful<gpui::Div>| d.bg(rgb(racks::SURFACE_CONTROL)).border(px(1.)).border_color(rgb(racks::LINE_HAIRLINE));
        let back = control(div().id("page back").flex_none().w(px(HEADER_CONTROL)).h(px(HEADER_CONTROL)).rounded_full().flex().items_center().justify_center())
            .child(self.symbol("chevron.left", 17., racks::TEXT_PRIMARY))
            .on_click(cx.listener(move |this, _, _, cx| this.go_back(to, cx)));
        // An agent's page names the agent over its space and harness, centred, as AgentHeader.swift does.
        let agent = shown.filter(|l| l.kind == "agent");
        // A tap on the title opens the panes list.
        let mut title = control(div().id("page title").flex_1().min_w_0().overflow_hidden().h(px(HEADER_CONTROL)).rounded_full().px(px(12.)).flex().flex_row().items_center().gap(px(GAP_SMALL)))
            .when(agent.is_some(), |d| d.justify_center())
            .on_click(cx.listener(|this, _, _, cx| {
                log::info!("wheel-ios: panes list open");
                this.panes_open = true;
                cx.notify();
            }));
        if let Some(leaf) = shown.filter(|_| agent.is_none()) {
            title = title.child(self.tile_source().div(header::tile(leaf), 24., 6., 10., cx));
        }
        let (name, place) = match agent {
            Some(leaf) => (
                wheel_gpui_core::settings::agent_title(leaf.agent.as_deref().unwrap_or("agent")),
                [Some(space_name), leaf.harness.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" · "),
            ),
            None => (shown.map(pane_name).unwrap_or_else(|| space_name.to_owned()), space_name.to_owned()),
        };
        let subtitle = if up { place } else { format!("{place} · Reconnecting…") };
        title = title.child(div().flex_1().flex().flex_col().min_w_0().when(agent.is_some(), |d| d.items_center())
            .child(div().text_size(px(racks::size::HEADER_TITLE)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_PRIMARY)).truncate().child(name))
            .child(div().text_size(px(racks::size::HEADER_SUBTITLE)).text_color(rgb(racks::TEXT_SECONDARY)).truncate().child(subtitle)));
        div().absolute().top_0().left_0().right_0().pt(px(top + GAP)).pb(px(GAP)).px(px(HEADER_SIDE)).bg(rgb(bg))
            .border_b(px(1.)).border_color(rgb(racks::LINE_SEPARATOR))
            .flex().flex_row().items_center().gap(px(GAP_SMALL))
            .child(back)
            .child(title)
            .children(shown.map(|leaf| self.header_pill(server, leaf, cx)))
    }

    /// The header's right pill: the session overview and the page's ⋯.
    fn header_pill(&self, server: usize, leaf: &Leaf, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex_none()
            .h(px(HEADER_CONTROL))
            .pl(px(PILL_LEADING))
            .pr(px(PILL_TRAILING))
            .flex()
            .items_center()
            .rounded_full()
            .bg(rgb(racks::SURFACE_CONTROL))
            .border(px(1.))
            .border_color(rgb(racks::LINE_HAIRLINE))
            .child(
                div().id("overview button").w(px(PILL_INNER_W)).h(px(PILL_INNER)).flex().items_center().justify_center().child(self.symbol("square.on.square", 15., racks::TEXT_PRIMARY)).on_click(cx.listener(|this, _, _, cx| {
                    if let Route::Space { server, space, .. } = this.route.clone() {
                        this.open_overview(server, &space, cx);
                    }
                })),
            )
            .child(self.menu_button(server, leaf, (PILL_INNER_W, PILL_INNER)))
    }

    /// Where a header's Back goes.
    fn go_back(&mut self, to: Back, cx: &mut Context<Self>) {
        log::info!("wheel-ios: back to {to:?}");
        match to {
            Back::Home => self.show(Route::Home, cx),
            Back::List => self.panes_open = false,
            Back::Tray => {
                self.tray_open = None;
                self.report_view();
                self.sync_plugins();
                self.sync_agents();
            }
        }
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)] // one call site; each is a distinct input of the pill
    fn pane_pill(&self, server: usize, space: &str, pages: &[Leaf], tray: &[Leaf], page: usize, bottom: f32, cx: &mut Context<Self>) -> gpui::Div {
        let mut items = div().h(px(PILL_H)).px(px(PILL_INSET)).rounded_full().bg(gpui::rgba(racks::FLOATING_CONTROL_RGBA)).border(px(1.)).border_color(rgb(racks::SURFACE_RAISED))
            .relative().flex().flex_row().items_center().gap(px(PILL_ITEM_GAP));
        // The shown page's mark slides with the pages.
        let count = pages.len() + usize::from(!tray.is_empty());
        if count > 0 {
            let at = self.motion.pages(page).0.clamp(0., (count - 1) as f32);
            items = items.child(div().absolute().left(px(PILL_INSET + at * (PILL_ITEM_W + PILL_ITEM_GAP))).top(px((PILL_H - 2. - PILL_ITEM_H) / 2.)).w(px(PILL_ITEM_W)).h(px(PILL_ITEM_H)).rounded_full().bg(rgb(racks::SURFACE_SELECTED)));
        }
        for (i, leaf) in pages.iter().enumerate() {
            let shown = i == page;
            let needs_you = matches!(leaf.status, Some(PaneStatus::NeedsYou { .. }));
            let space = space.to_owned();
            let mut item = div().id(format!("pill item {}", leaf.id)).relative().w(px(PILL_ITEM_W)).h(px(PILL_ITEM_H)).rounded_full().flex().items_center().justify_center()
                .child(self.tile_source().div(header::tile(leaf), 20., 5., 9., cx))
                .on_click(cx.listener(move |this, _, _, cx| this.show(Route::Space { server, space: space.clone(), page: i }, cx)));
            if needs_you && !shown {
                item = item.child(div().absolute().top(px(4.)).right(px(7.)).w(px(PILL_DOT)).h(px(PILL_DOT)).rounded_full().bg(rgb(racks::NEEDS_YOU)));
            }
            items = items.child(item);
        }
        if !tray.is_empty() {
            let (i, shown) = (pages.len(), page == pages.len());
            let needs_you = tray.iter().any(|l| matches!(l.status, Some(PaneStatus::NeedsYou { .. })));
            let space = space.to_owned();
            items = items.child(
                div().id("pill item tray").relative().w(px(PILL_ITEM_W)).h(px(PILL_ITEM_H)).rounded_full().flex().items_center().justify_center()
                    .child(self.symbol("tray", PILL_SYMBOL, racks::TEXT_PRIMARY))
                    .when(needs_you && !shown, |d| d.child(div().absolute().top(px(4.)).right(px(7.)).w(px(PILL_DOT)).h(px(PILL_DOT)).rounded_full().bg(rgb(racks::NEEDS_YOU))))
                    .on_click(cx.listener(move |this, _, _, cx| this.show(Route::Space { server, space: space.clone(), page: i }, cx))),
            );
        }
        // The + makes a pane beside the one on screen, else the first; off while wheeld does not answer.
        let up = self.remotes.get(server).is_some_and(|r| r.up);
        let beside = pages.get(page).or(pages.first()).map(|l| l.id.clone());
        let agents = self.remotes.get(server).map(|r| r.agents.clone()).unwrap_or_default();
        let plus = self
            .native_menu(&format!("new:{server}:{}", beside.clone().unwrap_or_default()), "New pane", wheel_gpui_core::pane_menu::new_pane_entries(&agents), up && beside.is_some(), (PILL_H, PILL_H))
            .rounded_full()
            .bg(gpui::rgba(racks::FLOATING_CONTROL_RGBA))
            .border(px(1.))
            .border_color(rgb(racks::SURFACE_RAISED))
            .when(!up, |d| d.opacity(0.4))
            .child(self.symbol("plus", PILL_PLUS, racks::TEXT_PRIMARY));
        div().absolute().left_0().right_0().bottom(px(bottom.max(0.) + PILL_BOTTOM - 20.)).flex().justify_center().items_center().gap(px(PILL_PLUS_GAP)).child(items).child(plus)
    }
}

/// Where a header's Back goes: home, out of the panes list, or from a backgrounded pane to the tray's list.
#[derive(Clone, Copy, Debug)]
pub enum Back {
    Home,
    List,
    Tray,
}

trait WhenNot: Sized {
    fn when_not(self, cond: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if cond { self } else { f(self) }
    }
}
impl WhenNot for gpui::Div {}
impl WhenNot for gpui::Stateful<gpui::Div> {}

/// A pane whose page is a web view behind the GPUI view: nothing may paint over its place.
fn is_web(leaf: &Leaf) -> bool {
    matches!(leaf.kind.as_str(), "browser" | "web")
}
