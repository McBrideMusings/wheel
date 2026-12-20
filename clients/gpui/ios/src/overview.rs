//! The session overview, over the pages: one page per space of the shown session, a rect per pane
//! holding the pane drawn small; a tap on a rect shows that pane. A header names the pane the
//! space shows and switches sessions; a footer switches servers. As
//! `apple/iOS/Sources/SessionOverview.swift` draws it.
use crate::app::{Phone, Route, plugin_key};
use crate::space::{Swipe, pane_name};
use gpui::{Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _, ScrollDelta, ScrollWheelEvent, StatefulInteractiveElement as _, Styled as _, TouchPhase, Window, div, prelude::FluentBuilder as _, px, rgb, size};
use wheel_gpui_core::{header, layout::Leaf, pane_menu::Entry, racks};
use wheel_proto::PaneStatus;
use wheel_views::shrink::shrink;

/// The size a pane is laid out at before it is shrunk into its rect (`SessionOverview.paneSize`).
const PANE_W: f32 = 390.;
const PANE_H: f32 = 515.;
/// The grid's margins and the rects' gaps.
const SIDE: f32 = 18.;
const GAP: f32 = 12.;
const ROW_GAP: f32 = 20.;
/// The room around a preview that the shown pane's outline takes, kept on every rect.
const RING: f32 = 5.;
const RING_W: f32 = 3.;
const RADIUS: f32 = 22.;
/// A transcript preview's rows: more than a pane's height holds.
const PREVIEW_ROWS: usize = 12;
const HEADER_CONTROL: f32 = 44.;
/// The share of the screen's width a swipe must travel to move to the next space.
const TURN_SHARE: f32 = 0.22;

/// The overview while it is open: its server and the space its page shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Overview {
    pub server: usize,
    pub space: String,
}

impl Phone {
    pub(crate) fn open_overview(&mut self, server: usize, space: &str, cx: &mut Context<Self>) {
        log::info!("wheel-ios: overview open: {space}, {} spaces", self.overview_spaces(server, space).len());
        self.overview = Some(Overview { server, space: space.to_owned() });
        self.swipe = Swipe::default();
        self.sync_plugins();
        cx.notify();
    }

    pub(crate) fn close_overview(&mut self, cx: &mut Context<Self>) {
        log::info!("wheel-ios: overview close");
        self.overview = None;
        self.swipe = Swipe::default();
        cx.notify();
    }

    /// The spaces of the session holding `space`, in order.
    fn overview_spaces(&self, server: usize, space: &str) -> Vec<String> {
        let Some(remote) = self.remotes.get(server) else { return vec![] };
        let session = remote.layout.sessions.iter().find(|s| s.spaces.iter().any(|id| id == space));
        session.map(|s| s.spaces.iter().filter(|id| remote.space(id).is_some()).cloned().collect()).unwrap_or_else(|| vec![space.to_owned()])
    }

    /// The pane a space shows: the page on screen for the routed space, else its first.
    fn overview_shown(&self, server: usize, space: &str) -> Option<Leaf> {
        let s = self.remotes.get(server)?.space(space)?;
        match &self.route {
            Route::Space { server: rs, space: rspace, page } if *rs == server && rspace == space => Phone::pages(s).get(*page).cloned().or_else(|| Phone::pages(s).first().cloned()),
            _ => Phone::pages(s).first().cloned(),
        }
    }

    pub(crate) fn overview_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let Some(Overview { server, space }) = self.overview.clone() else { return div().id("overview") };
        let Some(leaves) = self.remotes.get(server).and_then(|r| r.space(&space)).map(Phone::pages) else { return div().id("overview") };
        let safe = window.safe_area_insets();
        let w = window.viewport_size().width.as_f32();
        let width = ((w - SIDE * 2. - GAP) / 2.).floor();
        let shown = self.overview_shown(server, &space);
        let mut grid = div().w(px(width * 2. + GAP)).mx_auto().pt(px(GAP)).pb(px(GAP)).flex().flex_col().gap(px(ROW_GAP));
        for pair in leaves.chunks(2) {
            let mut row = div().flex().flex_row().gap(px(GAP));
            for leaf in pair {
                let is_shown = shown.as_ref().is_some_and(|s| s.id == leaf.id);
                row = row.child(self.overview_rect(server, &space, leaf, is_shown, width, window, cx));
            }
            grid = grid.child(row);
        }
        let body = div()
            .id("overview grid")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(grid)
            .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, window, cx| this.overview_swiped(e, window, cx)));
        div()
            .id("overview")
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(racks::BG_OVERVIEW))
            .child(self.overview_header(server, &space, shown.as_ref(), safe.top.as_f32(), cx))
            .child(body)
            .child(self.overview_footer(server, &space, safe.bottom.as_f32()))
    }

    #[allow(clippy::too_many_arguments)] // one call site; each is a distinct input of the rect
    fn overview_rect(&mut self, server: usize, space: &str, leaf: &Leaf, shown: bool, width: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let inner = width - 2. * RING;
        let scale = inner / PANE_W;
        let needs = matches!(leaf.status, Some(PaneStatus::NeedsYou { .. }));
        let preview = self.overview_preview(server, leaf, inner, window, cx);
        let frame = div()
            .relative()
            .p(px(RING))
            .child(div().w(px(inner)).h(px(PANE_H * scale)).rounded(px(RADIUS)).overflow_hidden().bg(rgb(racks::BG_PANE)).child(shrink(preview, size(px(PANE_W), px(PANE_H)), scale)))
            .when(shown, |d| d.child(div().absolute().inset_0().rounded(px(RADIUS + RING)).border(px(RING_W)).border_color(rgb(racks::TEXT_PRIMARY))));
        let label = div()
            .px(px(8.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .child(self.tile_source().div(header::tile(leaf), 28., 7., 12., cx))
            .child(div().flex_1().min_w_0().truncate().text_size(px(racks::size::HEADER_SUBTITLE)).text_color(rgb(if shown { racks::TEXT_PRIMARY } else { racks::TEXT_SECONDARY })).child(pane_name(leaf)))
            .child(div().flex_none().w(px(7.)).h(px(7.)).rounded_full().when(needs, |d| d.bg(rgb(racks::NEEDS_YOU))));
        let (space, pane) = (space.to_owned(), leaf.id.clone());
        div()
            .id(format!("overview pane {}", leaf.id))
            .w(px(width))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(frame)
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                log::info!("wheel-ios: overview tap {pane} in {space}");
                let page = this.remotes.get(server).and_then(|r| r.space(&space)).and_then(|s| Phone::pages(s).iter().position(|l| l.id == pane)).unwrap_or(0);
                this.overview = None;
                this.show(Route::Space { server, space: space.clone(), page }, cx);
            }))
    }

    /// What a rect holds, laid out at a pane's size: an agent's latest rows, a terminal's screen,
    /// else the pane's tile and name.
    fn overview_preview(&mut self, server: usize, leaf: &Leaf, inner: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        if leaf.kind == "agent"
            && let Some(key) = leaf.agent.as_deref().map(|a| plugin_key(server, a)).filter(|k| self.chats.contains_key(k))
        {
            let rows = self.chats[&key].transcript.rows.len();
            let mut col = div().size_full().px(px(14.)).py(px(12.)).flex().flex_col().justify_end().overflow_hidden().text_size(px(wheel_views::chat::METRICS.size as f32)).text_color(rgb(racks::TEXT_PRIMARY));
            if rows == 0 {
                col = col.justify_center().items_center().text_color(rgb(racks::TEXT_SECONDARY)).child("Give this agent a task.");
            }
            for ix in rows.saturating_sub(PREVIEW_ROWS)..rows {
                col = col.child(self.agent_row(&key, ix, cx));
            }
            return col.into_any_element();
        }
        if leaf.kind == "terminal" {
            let key = leaf.term.as_deref().map(|t| crate::terminal::term_key(server, t));
            // The screen paints its own background, so it takes the rect's corners itself.
            return self.term_screen(server, key, false, PANE_W, PANE_H, RADIUS * PANE_W / inner, window, cx).into_any_element();
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(14.))
            .child(self.tile_source().div(header::tile(leaf), 56., 14., 22., cx))
            .child(div().text_size(px(22.)).text_color(rgb(racks::TEXT_SECONDARY)).child(pane_name(leaf)))
            .into_any_element()
    }

    /// ✕, the shown pane's tile, its name over the session's (a menu of sessions), and its ⋯.
    fn overview_header(&self, server: usize, space: &str, shown: Option<&Leaf>, top: f32, cx: &mut Context<Self>) -> gpui::Div {
        let control = |d: gpui::Div| d.bg(rgb(racks::SURFACE_CONTROL)).border(px(1.)).border_color(rgb(racks::LINE_HAIRLINE));
        let close = control(div())
            .id("overview close")
            .flex_none()
            .w(px(HEADER_CONTROL))
            .h(px(HEADER_CONTROL))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .child(self.symbol("xmark", 17., racks::TEXT_PRIMARY))
            .on_click(cx.listener(|this, _, _, cx| this.close_overview(cx)));
        let remote = &self.remotes[server];
        let session = remote.layout.sessions.iter().find(|s| s.spaces.iter().any(|id| id == space));
        let sessions: Vec<Entry> = remote.layout.sessions.iter().map(|s| Entry::action(&s.id, &s.name, "").checked(session.is_some_and(|c| c.id == s.id))).collect();
        let title = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h(px(HEADER_CONTROL))
            .flex()
            .flex_col()
            .justify_center()
            .child(div().text_size(px(racks::size::HEADER_TITLE)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_PRIMARY)).truncate().child(shown.map_or_else(|| "No panes".to_owned(), pane_name)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(racks::size::HEADER_SUBTITLE))
                    .text_color(rgb(racks::TEXT_SECONDARY))
                    .child(div().truncate().child(session.map(|s| s.name.clone()).unwrap_or_default()))
                    .child(self.symbol("chevron.down", 10., racks::TEXT_SECONDARY)),
            )
            .child(self.native_menu(&format!("session:{server}:{space}"), "Sessions", sessions, true, (1., 1.)).absolute().inset_0().size_full());
        div()
            .flex_none()
            .pt(px(top + 10.))
            .pb(px(10.))
            .px(px(14.))
            .border_b(px(1.))
            .border_color(rgb(racks::LINE_SEPARATOR))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .child(close)
            .children(shown.map(|leaf| self.tile_source().div(header::tile(leaf), 28., 7., 12., cx)))
            .child(title)
            .children(shown.map(|leaf| control(self.menu_button(server, leaf, (HEADER_CONTROL, HEADER_CONTROL))).rounded_full()))
    }

    /// The server's name (a menu of servers), the space's name, and a dot per space.
    fn overview_footer(&self, server: usize, space: &str, bottom: f32) -> gpui::Div {
        let servers: Vec<Entry> = self.order.iter().map(|&i| (i, &self.remotes[i])).map(|(i, r)| Entry::action(&i.to_string(), r.name(), r.icon()).checked(i == server)).collect();
        let name = self.remotes[server].name().to_owned();
        let picker = self
            .native_menu(&format!("server:{server}:{space}"), "Servers", servers, true, (1., 1.))
            .w_auto()
            .h(px(HEADER_CONTROL))
            .px(px(18.))
            .gap(px(10.))
            .rounded_full()
            .bg(rgb(racks::SURFACE_CONTROL))
            .border(px(1.))
            .border_color(rgb(racks::LINE_HAIRLINE))
            .text_size(px(racks::size::HEADER_TITLE))
            .font_weight(FontWeight::SEMIBOLD)
            .child(self.symbol("display", 15., racks::TEXT_PRIMARY))
            .child(name)
            .child(self.symbol("chevron.up.chevron.down", 11., racks::TEXT_PRIMARY));
        let spaces = self.overview_spaces(server, space);
        let space_name = self.remotes[server].space(space).map(|s| s.name.clone()).unwrap_or_default();
        let mut dots = div().flex().flex_row().gap(px(10.));
        for other in &spaces {
            dots = dots.child(div().w(px(8.)).h(px(8.)).rounded_full().bg(rgb(if other == space { racks::TEXT_PRIMARY } else { racks::LINE_DIVIDER })));
        }
        div()
            .flex_none()
            .pt(px(12.))
            .pb(px(bottom.max(12.)))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(14.))
            .child(picker)
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_PRIMARY)).truncate().child(space_name))
            .child(dots)
    }

    /// A sideways pan that went far enough turns to the session's next or previous space.
    fn overview_swiped(&mut self, e: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ScrollDelta::Pixels(d) = e.delta else { return };
        match e.touch_phase {
            TouchPhase::Started => self.swipe = Swipe { dx: d.x.as_f32(), dy: d.y.as_f32(), live: true },
            TouchPhase::Moved if self.swipe.live => {
                self.swipe.dx += d.x.as_f32();
                self.swipe.dy += d.y.as_f32();
            }
            TouchPhase::Ended if self.swipe.live => {
                let Swipe { dx, dy, .. } = std::mem::take(&mut self.swipe);
                let Some(Overview { server, space }) = self.overview.clone() else { return };
                if dx.abs() > dy.abs() && dx.abs() > window.viewport_size().width.as_f32() * TURN_SHARE {
                    let spaces = self.overview_spaces(server, &space);
                    let at = spaces.iter().position(|s| *s == space).unwrap_or(0);
                    let to = if dx < 0. { (at + 1).min(spaces.len().saturating_sub(1)) } else { at.saturating_sub(1) };
                    if to != at {
                        log::info!("wheel-ios: overview page {}", spaces[to]);
                        self.overview = Some(Overview { server, space: spaces[to].clone() });
                        cx.notify();
                    }
                }
            }
            _ => {}
        }
    }

    /// A pick from the overview's session or server menu.
    pub(crate) fn overview_picked(&mut self, kind: &str, server: usize, id: &str, cx: &mut Context<Self>) {
        match kind {
            "session" => {
                let first = self.remotes.get(server).and_then(|r| r.layout.sessions.iter().find(|s| s.id == id)).and_then(|s| s.spaces.first().cloned());
                log::info!("wheel-ios: overview session {id}");
                if let Some(space) = first {
                    self.overview = Some(Overview { server, space });
                }
            }
            "server" => {
                let Ok(to) = id.parse::<usize>() else { return };
                log::info!("wheel-ios: overview server {to}");
                self.overview = None;
                let first = self.remotes.get(to).and_then(|r| r.layout.sessions.iter().flat_map(|s| s.spaces.iter()).find(|id| r.space(id).is_some()).cloned());
                let route = first.map_or(Route::Home, |space| Route::Space { server: to, space, page: 0 });
                self.show(route, cx);
            }
            _ => {}
        }
        cx.notify();
    }
}
