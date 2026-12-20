//! Home: every kept server, its sessions and each session's spaces in a rounded card, a row per
//! space with its focused pane's tile, an orange dot while a pane needs the person and `•••` while
//! an agent works. A row opens its space; holding a finger on it opens its menu. Drawn as `apple/iOS/Sources/HomeView.swift` draws it.
use crate::{
    app::{Phone, Route},
    native,
};
use gpui::{AppContext as _, Context, FontWeight, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div, px, rgb};
use wheel_gpui_core::{header, layout::Space, pane_menu, racks};
use wheel_proto::{ClientMsg, PaneStatus};

/// Racks.Space, HANDOFF.md §3.
const LIST_SIDE: f32 = 16.;
const GAP_LARGE: f32 = 12.;
const HOME_ROW: f32 = 52.;
const TILE: f32 = 34.;
const HIT: f32 = 44.;
const ROW_CARD_RADIUS: f32 = 26.;
const BOTTOM_BUTTON: f32 = 56.;

impl Phone {
    pub(crate) fn home(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        // A launch's agents sheet opens over home once a server has listed its spaces.
        if self.start_sheet.as_deref() == Some("agents") && self.remotes.iter().any(|r| r.up && !r.layout.spaces.is_empty()) {
            self.start_sheet = None;
            self.open_sheet(crate::sheet::Sheet::Agents, cx);
        }
        let safe = window.safe_area_insets();
        let mut list = div().id("home").flex().flex_col().size_full().overflow_y_scroll().px(px(LIST_SIDE)).pt(safe.top).pb(safe.bottom + px(BOTTOM_BUTTON + 24.));
        if self.order.is_empty() {
            list = list.child(div().pt(px(80.)).flex().justify_center().text_color(rgb(racks::TEXT_SECONDARY)).child("No Remote Hosts"));
        }
        for server in self.order.clone() {
            list = list.child(self.host(server, cx));
        }
        div().relative().size_full().child(list).child(self.bottom_bar(safe.bottom, cx))
    }

    fn host(&self, server: usize, cx: &mut Context<Self>) -> gpui::Div {
        let remote = &self.remotes[server];
        let up = remote.up;
        let mut col = div().flex().flex_col().when_some_opacity(!up, 0.5);
        let mut head = div().flex().flex_row().items_center().gap(px(GAP_LARGE)).min_h(px(HIT)).pt(px(20.))
            .child(div().w(px(34.)).flex().justify_center().child(self.symbol(remote.icon(), 22., racks::TEXT_SECONDARY)))
            .child(div().text_size(px(racks::size::HOST_NAME)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_PRIMARY)).truncate().child(remote.name().to_owned()));
        if let Some(why) = &remote.refused {
            log::debug!("wheel-ios: {} refuses: {why}", remote.label);
            head = head.child(div().id(format!("pair again {server}")).text_size(px(racks::size::CAPTION)).text_color(rgb(racks::STOPPED)).truncate().child("No longer accepts this phone")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.repair = Some(server);
                    cx.notify();
                })));
        } else if !up {
            let words = match remote.down.as_deref() {
                Some("connecting") | None => "Connecting…".to_owned(),
                Some(reason) if reason.contains("older") || reason.contains("newer") => reason.to_owned(),
                Some(_) => "Unreachable".to_owned(),
            };
            head = head.child(div().text_size(px(racks::size::CAPTION)).text_color(rgb(racks::TEXT_TERTIARY)).truncate().child(words));
        }
        use wheel_gpui_core::pane_menu::Entry;
        let entries = vec![
            Entry::action("new-session", "New Session", "plus").enabled(up),
            Entry::action("settings", "Settings", "gearshape"),
            Entry::action("add-host", "Add Remote Host…", "plus"),
            Entry::group(vec![Entry::action("forget", "Forget Server", "xmark").destructive()]),
        ];
        head = head.child(div().flex_1()).child(self.native_menu(&format!("host:{server}:-"), "Host", entries, true, (HIT, HIT)).child(self.symbol("ellipsis", 17., racks::TEXT_SECONDARY)));
        col = col.child(head);
        for session in &remote.layout.sessions {
            let key = format!("{}/{}", remote.id, session.id);
            let folded = self.folded.contains(&key);
            let spaces: Vec<&Space> = session.spaces.iter().filter_map(|id| remote.space(id)).filter(|s| self.matches_search(&s.name, cx)).collect();
            let fold_key = key.clone();
            let session_id = session.id.clone();
            let header = div().flex().flex_row().items_center().pl(px(LIST_SIDE)).pt(px(GAP_LARGE))
                .child(div().flex_1().text_size(px(racks::size::SECTION_HEADER)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_SECONDARY)).truncate().child(session.name.clone()))
                .child(div().id(format!("new space {key}")).w(px(HIT)).h(px(HIT)).flex().items_center().justify_center()
                    .child(self.symbol("plus.circle", 19., racks::TEXT_SECONDARY))
                    .on_click(cx.listener(move |this, _, _, cx| this.new_space(server, &session_id, cx))))
                .child(div().id(format!("fold {key}")).w(px(HIT)).h(px(HIT)).flex().items_center().justify_center()
                    .child(self.symbol(if folded { "chevron.right" } else { "chevron.down" }, 15., racks::TEXT_SECONDARY))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let open = this.folded.remove(&fold_key);
                        if !open {
                            this.folded.insert(fold_key.clone());
                        }
                        this.motion.fold(format!("session {fold_key}"), open);
                        log::info!("wheel-ios: home: {fold_key} {}", if this.folded.contains(&fold_key) { "collapsed" } else { "expanded" });
                        cx.notify();
                    })));
            col = col.child(header);
            let grown = self.motion.grown(&format!("session {key}"));
            if folded && grown.is_none() {
                continue;
            }
            let mut card = div().flex().flex_col().py(px(4.)).bg(rgb(racks::SURFACE_CARD)).rounded(px(ROW_CARD_RADIUS));
            if spaces.is_empty() {
                card = card.child(div().min_h(px(HOME_ROW)).flex().items_center().justify_center().text_size(px(racks::size::CAPTION)).text_color(rgb(racks::TEXT_TERTIARY)).child("No spaces"));
            }
            for (i, space) in spaces.into_iter().enumerate() {
                if i > 0 {
                    card = card.child(div().h(px(1.)).ml(px(LIST_SIDE + TILE + GAP_LARGE)).mr(px(LIST_SIDE)).bg(rgb(racks::LINE_DIVIDER)));
                }
                card = card.child(self.space_row(server, space, cx));
            }
            col = match grown {
                Some(share) => col.child(wheel_views::reveal::reveal(format!("session {key}"), share, card)),
                None => col.child(card),
            };
        }
        if up && remote.layout.sessions.is_empty() {
            col = col.child(div().py(px(10.)).text_size(px(racks::size::CAPTION)).text_color(rgb(racks::TEXT_TERTIARY)).child("No sessions"));
        }
        col
    }

    fn space_row(&self, server: usize, space: &Space, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let statuses: Vec<&PaneStatus> = space.all().filter_map(|l| l.status.as_ref()).collect();
        let needs_you = statuses.iter().any(|s| matches!(s, PaneStatus::NeedsYou { .. }));
        let working = statuses.iter().any(|s| matches!(s, PaneStatus::Working { .. }));
        let panes = Phone::pages(space);
        let front = panes.first().map(header::tile).unwrap_or_else(|| header::kind_tile("empty", None));
        let mut tile = div().relative().w(px(TILE)).h(px(TILE)).flex_none();
        if panes.len() > 1 {
            tile = tile.child(div().absolute().left(px(0.)).top(px(-5.)).w(px(TILE - 6.)).h(px(TILE)).rounded(px(9.)).bg(gpui::rgba((racks::TEXT_TERTIARY << 8) | 0x8C)));
        }
        // The pane's mark, 12 pt in from each edge of a raised square, as PaneTile.image(size: tile - 12).
        tile = tile.child(div().absolute().left_0().top_0().w(px(TILE)).h(px(TILE)).rounded(px(9.)).bg(rgb(racks::SURFACE_RAISED)).flex().items_center().justify_center()
            .child(self.tile_source().div(front, TILE - 12., 5., 11., cx)));
        if needs_you {
            tile = tile.child(div().absolute().right(px(-3.)).top(px(-3.)).w(px(11.)).h(px(11.)).rounded_full().bg(rgb(racks::NEEDS_YOU)).border(px(1.5)).border_color(rgb(racks::SURFACE_CARD)));
        }
        let id = space.id.clone();
        let remote = &self.remotes[server];
        let others: Vec<(String, String)> = remote.layout.sessions.iter().filter(|s| !s.spaces.contains(&space.id)).map(|s| (s.id.clone(), s.name.clone())).collect();
        let menu = self.context_menu(&format!("space:{server}:{}", space.id), &space.name, pane_menu::space_entries(&others, remote.up));
        div().id(format!("space {}", space.id)).relative().flex().flex_row().items_center().gap(px(GAP_LARGE)).px(px(LIST_SIDE)).min_h(px(HOME_ROW + 10.))
            .child(menu)
            .child(tile)
            .child(div().flex_1().text_size(px(racks::size::ROW_TITLE)).text_color(rgb(racks::TEXT_PRIMARY)).truncate().child(space.name.clone()))
            .child(div().when_some_opacity(!working, 0.).child(self.symbol("ellipsis", 15., racks::TEXT_TERTIARY)))
            .child(self.symbol("chevron.right", 15., racks::TEXT_TERTIARY))
            .on_click(cx.listener(move |this, _, _, cx| {
                log::info!("wheel-ios: home: open {id}");
                this.show(Route::Space { server, space: id.clone(), page: 0 }, cx);
            }))
    }

    /// A pick from space `space`'s long-press menu: rename asks for the name, close asks first while
    /// an agent works, the rest go to wheeld.
    pub(crate) fn space_action(&mut self, server: usize, space: &str, id: &str) {
        log::info!("wheel-ios: home: {id} on {space}");
        let Some(s) = self.remotes.get(server).and_then(|r| r.space(space)) else { return };
        match id {
            "rename" => native::alert(&format!("rename-space:{server}:{space}"), "Rename space", "", false, Some(native::Field { placeholder: "Name", text: &s.name, url: false }), &[
                native::AlertButton { id: "cancel", title: "Cancel", style: 1 },
                native::AlertButton { id: "rename", title: "Rename", style: 0 },
            ]),
            "close" => match pane_menu::close_space_question(s) {
                Some(question) => native::alert(&format!("close-space:{server}:{space}"), &question, "", true, None, &[
                    native::AlertButton { id: "close", title: "Close Space", style: 2 },
                    native::AlertButton { id: "cancel", title: "Cancel", style: 1 },
                ]),
                None => self.space_op(server, space, "close", None),
            },
            other => self.space_op(server, space, other, None),
        }
    }

    /// Ask wheeld to change space `space`; a refusal shows as an alert.
    /// A session named `name`, its one space at wheeld's home.
    pub(crate) fn new_session(&mut self, server: usize, name: Option<&str>) {
        let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else { return };
        let req = self.req();
        log::info!("wheel-ios: home: new session sent");
        self.menu_reqs.insert(req);
        if let Some(remote) = self.remotes.get(server) {
            remote.send(&ClientMsg::SessionNew { req: Some(req), name: name.to_owned(), dir: Some("~".into()) });
        }
    }

    pub(crate) fn space_op(&mut self, server: usize, space: &str, op: &str, text: Option<&str>) {
        let req = self.req();
        let space = space.to_owned();
        let message = match op.split_once(':') {
            Some(("move", session)) => ClientMsg::SessionMove { req: Some(req), space, session: session.to_owned(), index: None },
            _ => match op {
                "rename" => {
                    let Some(name) = text.map(str::trim).filter(|n| !n.is_empty()) else { return };
                    ClientMsg::SpaceRename { req: Some(req), space, name: name.to_owned() }
                }
                "close" => ClientMsg::SpaceClose { req: Some(req), id: space, if_empty: false },
                // A new pane beside the space's first, shown once it is made.
                "new-pane" => {
                    let Some(pane) = self.remotes.get(server).and_then(|r| r.space(&space)).and_then(|s| Phone::pages(s).first().map(|l| l.id.clone())) else { return };
                    self.made.insert(req, (server, crate::pane_menu::Then::Show));
                    ClientMsg::PaneSplit { req: Some(req), pane, dir: Some(wheel_proto::Dir::Right), focus: false, site: None }
                }
                _ => return,
            },
        };
        log::info!("wheel-ios: home: {op} sent");
        self.menu_reqs.insert(req);
        if let Some(remote) = self.remotes.get(server) {
            remote.send(&message);
        }
    }

    /// A new space in `session`, in the folder of the shown space's first pane, opened once wheeld makes it.
    fn new_space(&mut self, server: usize, session: &str, cx: &mut Context<Self>) {
        let req = self.req();
        let Some(remote) = self.remotes.get(server) else { return };
        log::info!("wheel-ios: home: new space in {session} on {}", remote.name());
        remote.send(&wheel_proto::ClientMsg::SpaceCreate { req: Some(req), cwd: None, name: None, focus: false, background: false, pane: None, session: Some(session.to_owned()) });
        self.opening = Some((server, req));
        cx.notify();
    }

    /// Whether a space named `name` passes home's search.
    fn matches_search(&self, name: &str, cx: &Context<Self>) -> bool {
        let Some(search) = &self.search else { return true };
        let query = search.read(cx).value().trim().to_lowercase();
        query.is_empty() || name.to_lowercase().contains(&query)
    }

    /// The three round buttons along the bottom: Settings, search, and the agents eye.
    fn bottom_bar(&self, bottom: gpui::Pixels, cx: &mut Context<Self>) -> gpui::Div {
        let needs_you = self.remotes.iter().flat_map(|r| &r.layout.spaces).flat_map(|s| s.all()).any(|l| matches!(l.status, Some(PaneStatus::NeedsYou { .. })));
        let round = |id: &'static str, symbol: gpui::AnyElement| {
            div().id(id).w(px(BOTTOM_BUTTON)).h(px(BOTTOM_BUTTON)).flex_none().rounded_full().bg(rgb(racks::SURFACE_BAR)).border(px(1.)).border_color(rgb(racks::LINE_HAIRLINE)).flex().items_center().justify_center().child(symbol)
        };
        // The dot sits over the button, outside it, so the button's border never crosses it.
        let mut eye = div().relative().flex_none().child(round("agents", self.symbol("eye", 20., racks::TEXT_PRIMARY)).on_click(cx.listener(|this, _, _, cx| {
            this.open_sheet(crate::sheet::Sheet::Agents, cx);
            cx.notify();
        })));
        if needs_you {
            eye = eye.child(div().absolute().right(px(4.)).top(px(4.)).w(px(10.)).h(px(10.)).rounded_full().bg(rgb(racks::NEEDS_YOU)));
        }
        let mut bar = div().absolute().left_0().right_0().bottom(bottom + px(8.)).px(px(LIST_SIDE + 4.)).flex().flex_row().items_center().gap(px(GAP_LARGE))
            .child(round("settings", self.symbol("gearshape", 20., racks::TEXT_PRIMARY)).tooltip(wheel_plugin_view::tooltip::tip("Settings")).on_click(cx.listener(|this, _, _, cx| {
                this.open_gear(None, cx);
                cx.notify();
            })));
        match &self.search {
            Some(field) => {
                bar = bar.child(div().flex_1().h(px(BOTTOM_BUTTON)).px(px(12.)).rounded_full().bg(rgb(racks::SURFACE_BAR)).border(px(1.)).border_color(rgb(racks::LINE_HAIRLINE)).flex().flex_row().items_center().gap(px(6.))
                    .child(self.symbol("magnifyingglass", 17., racks::TEXT_SECONDARY))
                    .child(div().flex_1().child(gpui_component::input::Input::new(field).appearance(false))))
                    .child(round("search off", self.symbol("xmark", 17., racks::TEXT_PRIMARY)).on_click(cx.listener(|this, _, _, cx| {
                        this.search = None;
                        cx.notify();
                    })));
            }
            None => {
                bar = bar.child(div().flex_1()).child(round("search", self.symbol("magnifyingglass", 20., racks::TEXT_PRIMARY)).on_click(cx.listener(|this, _, window, cx| {
                    let field = cx.new(|cx| gpui_component::input::InputState::new(window, cx).placeholder("Search spaces"));
                    cx.observe(&field, |_, _, cx| cx.notify()).detach();
                    field.update(cx, |f, cx| f.focus(window, cx));
                    this.search = Some(field);
                    cx.notify();
                })));
            }
        }
        bar.child(eye)
    }
}

/// `opacity` only when `on`, so a shown element keeps no opacity layer.
trait OpacityWhen: gpui::Styled + Sized {
    fn when_some_opacity(self, on: bool, opacity: f32) -> Self {
        if on { self.opacity(opacity) } else { self }
    }
}
impl<T: gpui::Styled> OpacityWhen for T {}
