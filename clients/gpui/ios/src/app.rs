//! The iPhone app: every kept wheeld's connection, what each holds (sessions, spaces, panes), and
//! which screen shows: home (`home.rs`), a space's pages (`space.rs`), or pairing (`pair.rs`) while
//! no server is kept. It reports what it shows to each wheeld as the window `phone` (ADR-0022).
use futures::StreamExt as _;
use gpui::{App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window, WindowOptions, div, prelude::FluentBuilder as _, px, rgb};
use gpui_component::Root;
use std::{collections::HashMap, rc::Rc};
use wheel_gpui_core::{
    daemon::{self, Connection, Endpoint, Event, Outbox},
    layout::{self, Layout, Leaf, Space},
    racks, servers,
};
use wheel_plugin_view::{Control, ImageState, PluginHost, PluginHosts, Scoped, Symbols};
use wheel_proto::{ClientMsg, ServerMsg};
use wheel_views::tile::{TileSource, Tiles};

/// The name this app pairs as, which `wheel remote devices` lists.
pub const DEVICE_NAME: &str = "iPhone (GPUI)";
/// The window name this app reports its view under.
const WINDOW: &str = "phone";
/// Pixels per point an iPhone draws at.
pub const BACKING: f32 = 3.;

/// One wheeld the app keeps: its connection and what it last said.
pub struct Remote {
    /// The server list's id, or `local` for a listener named at launch.
    pub id: String,
    pub label: String,
    pub endpoint: Endpoint,
    /// The way frames go to wheeld; none once the server is forgotten.
    pub out: Option<Outbox>,
    pub up: bool,
    /// Why the link is down, while it is.
    pub down: Option<String>,
    pub layout: Layout,
    /// `status.host`: the name it gives itself and its platform.
    pub host_name: Option<String>,
    pub platform: String,
    /// What its last `status` said it offers.
    pub offer: Option<wheel_proto::Offer>,
    /// The requests waiting on a person, oldest first (`perms::follow`).
    pub perms: Vec<wheel_proto::PermInfo>,
    /// The agents it can start, and whether it found each one's program.
    pub agents: Vec<wheel_proto::AgentInfo>,
    /// Each pane's info as it last listed it, by pane id; a fresh ask drops the old.
    pub pane_info: HashMap<String, Vec<wheel_proto::InfoField>>,
    /// Where this server's term streams report (`terminal.rs`).
    pub term_events: wheel_gpui_core::term_stream::Events,
    /// Kept so its socket lives as long as the server is kept; dropped when it is forgotten.
    connection: Option<Connection>,
    /// Why wheeld refused this phone's credential, while it does: the server is paired again.
    pub refused: Option<String>,
    /// Forgotten: no longer listed, connected or saved. Its slot stays, as every key holds its index.
    pub forgotten: bool,
}

impl Remote {
    pub fn name(&self) -> &str {
        self.host_name.as_deref().unwrap_or(&self.label)
    }
    /// The SF Symbol that marks the server: a Mac or a rack.
    pub fn icon(&self) -> &'static str {
        if self.platform.starts_with("linux") { "server.rack" } else { "laptopcomputer" }
    }
    /// Forgotten: the link closes and nothing of the server stays shown.
    pub fn forget(&mut self) {
        self.forgotten = true;
        self.up = false;
        self.refused = None;
        self.out = None;
        self.connection = None;
        self.layout = Layout::default();
        self.perms.clear();
    }
    pub fn space(&self, id: &str) -> Option<&Space> {
        self.layout.spaces.iter().find(|s| s.id == id)
    }
    pub(crate) fn send(&self, message: &ClientMsg) {
        if self.up && let Some(out) = &self.out {
            let _ = out.send(daemon::frame(message));
        }
    }
}

/// What the screen shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    Home,
    /// A space of server `server` (an index into `Phone::remotes`), on page `page`.
    Space { server: usize, space: String, page: usize },
}

/// Which pane a launch opens: `WHEEL_IOS_SPACE` or the space holding `WHEEL_IOS_PANE`.
#[derive(Clone, Debug, Default)]
pub struct Start {
    pub space: Option<String>,
    pub pane: Option<String>,
}

pub struct Phone {
    pub remotes: Vec<Remote>,
    /// The kept servers' indexes in the order home lists them (the saved list's order).
    pub order: Vec<usize>,
    /// A server that refused this phone, being paired again on the pairing screen.
    pub repair: Option<usize>,
    pub route: Route,
    pub start: Start,
    /// Text a launch types into the first terminal page or agent composer it opens
    /// (`WHEEL_IOS_TYPE`), a check's hook.
    pub start_typed: Option<String>,
    /// The pairing screen, while no server is kept or one is being added.
    pub pair: Option<Entity<crate::pair::PairScreen>>,
    /// Home's search field, while it shows.
    pub search: Option<Entity<gpui_component::input::InputState>>,
    /// Sessions folded on home, as `<server>/<session>`.
    pub folded: std::collections::HashSet<String>,
    /// A page swipe in progress: the horizontal distance so far, and whether it ended.
    pub swipe: crate::space::Swipe,
    /// A space asked for on home (its server and the request), opened once wheeld makes it.
    pub opening: Option<(usize, u64)>,
    /// The terms the shown page and its neighbours draw, by `terminal::term_key`.
    pub terms: HashMap<String, crate::terminal::PhoneTerm>,
    /// The agents the shown page and its neighbours draw, by `plugin_key(server, agent)`.
    pub chats: HashMap<String, crate::agent::PhoneChat>,
    /// The transcripts' texts as painted, their code highlights, diagrams and charts.
    pub drawn: Rc<Scoped<wheel_views::chat::Drawn>>,
    pub highlights: wheel_views::chat::Highlights,
    pub diagrams: wheel_views::diagrams::Diagrams,
    pub charts: wheel_views::charts::Charts,
    /// Each shown space's terminal look from its `terminal.*` settings, by `plugin_key(server, space)`.
    pub term_looks: HashMap<String, wheel_gpui_core::terminal::Look>,
    /// The keyboard's focus while a terminal page holds it.
    pub term_focus: gpui::FocusHandle,
    /// The key bar's ctrl, armed for the next key.
    pub ctrl_armed: bool,
    pub plugins: PluginHosts<()>,
    /// Which server each plugin host's key belongs to.
    pub plugin_servers: HashMap<String, usize>,
    pub controls: Rc<Scoped<Control>>,
    pub symbols: Symbols,
    pub tiles: Tiles,
    pub images: ImageState,
    pub next_req: u64,
    /// The sheet over the screen, while one is open.
    pub sheet: Option<crate::sheet::Sheet>,
    /// The sheet a launch opens over the first agent page it shows (`WHEEL_IOS_SHEET=tasks` or `tool`), a check's hook.
    pub start_sheet: Option<String>,
    /// `WHEEL_IOS_GEAR`: the gear's pages a check opens at launch (`Phone::gear_hook`).
    pub start_gear: Option<String>,
    /// The panes list shows in place of the shown space's pages, and its backgrounded agents.
    pub panes_open: bool,
    pub show_backgrounded: bool,
    /// The requests a menu sent, whose refusal shows as an alert.
    pub menu_reqs: std::collections::HashSet<u64>,
    /// Splits asked for from a menu, by request: what to do with the pane once wheeld makes it.
    pub made: HashMap<u64, (usize, crate::pane_menu::Then)>,
    /// The backgrounded pane the tray page shows in place of its list.
    pub tray_open: Option<String>,
    /// Each empty pane's picker, by `plugin_key(server, pane)`, and the listings asked for them.
    pub pickers: HashMap<String, crate::picker::PickerState>,
    pub picker_reqs: HashMap<u64, (String, crate::picker::Listing)>,
    /// The folder sheet's lists.
    pub folders: crate::folder::Folders,
    /// The menu items a launch runs on the first page it shows (`WHEEL_IOS_MENU`), a check's hook.
    pub start_menu: Vec<String>,
    /// The session overview, over the pages, while it is open.
    pub overview: Option<crate::overview::Overview>,
    /// Each browser page's state, as its page last sent it, by `<server>/<pane>`.
    pub browsers: HashMap<String, wheel_gpui_core::native::BrowserState>,
    pub address_fields: HashMap<String, crate::web::AddressField>,
    /// Typed text wheeld is reading, by request: the browser's key and the text.
    pub browser_reqs: HashMap<u64, (String, String)>,
    /// The server each `render_pane` / `inspect_pane` this phone is answering came from, by its id.
    pub render_asks: HashMap<u64, usize>,
    /// Each Files pane's page, by `<server>/<pane>`.
    pub files: crate::files::PhoneFiles,
    /// The gear's settings lists, writes and fields.
    pub gear: crate::gear::GearState,
    /// What the chats' links read and the files they asked wheeld about.
    pub links: crate::links::PhoneLinks,
    /// What is on its way to where the state says it is.
    pub motion: crate::motion::Motion,
}

impl Phone {
    pub fn req(&mut self) -> u64 {
        self.next_req += 1;
        self.next_req
    }

    pub fn tile_source(&self) -> TileSource<'_> {
        TileSource { symbols: &self.symbols, tiles: &self.tiles, raster: crate::symbols::symbol, backing: BACKING }
    }

    /// An SF Symbol drawn by UIKit, `size` points, in `color`.
    pub fn symbol(&self, name: &str, size: f32, color: u32) -> gpui::AnyElement {
        wheel_plugin_view::symbols::symbol(&self.symbols, crate::symbols::symbol, name, size, color).unwrap_or_else(|| div().into_any_element())
    }

    /// The panes a space's pages show, in order: the grid's, then each popped tree's.
    pub fn pages(space: &Space) -> Vec<Leaf> {
        space.shown().cloned().collect()
    }

    /// The backgrounded panes, the tray page's list.
    pub fn tray(space: &Space) -> Vec<Leaf> {
        space.backgrounded.iter().flat_map(wheel_gpui_core::layout::leaves_of).cloned().collect()
    }

    /// The pages a space has: one per shown pane, and the tray's last while any pane is backgrounded.
    pub fn page_count(space: &Space) -> usize {
        Self::pages(space).len() + usize::from(!space.backgrounded.is_empty())
    }

    /// The pane page `page` shows: a shown pane, or on the tray page the backgrounded pane open in it.
    pub fn page_leaf(&self, space: &Space, page: usize) -> Option<Leaf> {
        Self::leaf_of(space, page, self.tray_open.as_deref())
    }

    /// `page_leaf` with `open` the pane open on the tray page.
    pub fn leaf_of(space: &Space, page: usize, open: Option<&str>) -> Option<Leaf> {
        let pages = Self::pages(space);
        match pages.get(page) {
            Some(leaf) => Some(leaf.clone()),
            None if page == pages.len() => Self::tray(space).into_iter().find(|l| Some(l.id.as_str()) == open),
            None => None,
        }
    }

    /// Show `route`, and tell the server what the phone now shows.
    pub fn show(&mut self, route: Route, cx: &mut Context<Self>) {
        log::info!("wheel-ios: show {route:?}");
        // The panes list belongs to the space it opened over.
        let space_of = |r: &Route| if let Route::Space { server, space, .. } = r { Some((*server, space.clone())) } else { None };
        if space_of(&route) != space_of(&self.route) {
            self.panes_open = false;
            self.tray_open = None;
        }
        self.swipe = Default::default();
        self.route = route;
        if let Route::Space { server, space, .. } = &self.route
            && !self.term_looks.contains_key(&plugin_key(*server, space))
        {
            let (server, space) = (*server, space.clone());
            self.ask_settings(server, space);
        }
        self.report_view();
        self.sync_plugins();
        cx.notify();
    }

    /// `space`'s settings, resolved by its server; the reply sets its terminal look.
    fn ask_settings(&mut self, server: usize, space: String) {
        let req = self.req();
        if let Some(remote) = self.remotes.get(server) {
            remote.send(&ClientMsg::SettingsLs { req: Some(req), space: Some(space) });
        }
    }

    /// `view` to every server: the shown one names its space and pane, the others nothing.
    pub(crate) fn report_view(&self) {
        for (i, remote) in self.remotes.iter().enumerate() {
            let (session, space, pane) = match &self.route {
                Route::Space { server, space, page } if *server == i => {
                    let pane = remote.space(space).and_then(|s| self.page_leaf(s, *page)).map(|l| l.id);
                    let session = remote.layout.sessions.iter().find(|s| s.spaces.contains(space)).map(|s| s.id.clone());
                    (session, Some(space.clone()), pane)
                }
                _ => (None, None, None),
            };
            remote.send(&ClientMsg::View { req: None, window: WINDOW.into(), session, space, pane });
        }
    }

    /// The pane the screen shows now, with its server.
    pub fn shown_pane(&self) -> Option<(usize, Leaf)> {
        let Route::Space { server, space, page } = &self.route else { return None };
        let space = self.remotes.get(*server)?.space(space)?;
        Some((*server, self.page_leaf(space, *page)?))
    }

    /// Hosts for the plugin panes the screen shows, its neighbours and the screen still being left, and none for the rest.
    pub fn sync_plugins(&mut self) {
        let mut wanted: Vec<(usize, String)> = vec![];
        for (server, _, leaves) in std::iter::once(&self.place()).chain(self.motion.kept()).filter_map(|p| self.leaves_at(p, false)) {
            wanted.extend(leaves.into_iter().filter(|l| l.kind == "plugin").map(|l| (server, l.id)));
        }
        let keys: Vec<String> = wanted.iter().map(|(s, p)| plugin_key(*s, p)).collect();
        let gone: Vec<String> = self.plugins.keys().filter(|k| !keys.contains(k)).cloned().collect();
        for key in gone {
            self.drop_plugin(&key);
        }
        for (server, pane) in wanted {
            let key = plugin_key(server, &pane);
            if !self.plugins.contains_key(&key) {
                self.plugins.insert(key.clone(), PluginHost::default());
                self.plugin_servers.insert(key.clone(), server);
                self.request_source(&key);
            }
        }
    }

    fn on_event(&mut self, server: usize, event: Event, cx: &mut Context<Self>) {
        let Some(remote) = self.remotes.get_mut(server) else { return };
        match event {
            Event::Up(_) => {
                remote.up = true;
                remote.down = None;
                remote.refused = None;
                log::info!("wheel-ios: {} is up", remote.label);
                // A new connection attaches each agent again.
                self.chats.retain(|_, c| c.server != server);
                self.report_view();
                self.plugins_up(server);
                self.files_up(server);
                self.links_up(server);
                // `wheel pane shot|eval|dom --on phone` reach this phone's pages.
                self.remotes[server].send(&ClientMsg::RenderOffer { kind: wheel_proto::ClientKind::Phone });
            }
            Event::Down(reason) => {
                log::info!("wheel-ios: {} is down: {reason}", remote.label);
                remote.up = false;
                remote.down = Some(reason);
                self.plugins_down(server);
            }
            Event::CredentialRefused(reason) => {
                log::info!("wheel-ios: {} refused this phone: {reason}", remote.label);
                remote.up = false;
                remote.down = Some(reason.clone());
                remote.refused = Some(reason);
                self.plugins_down(server);
                // The server shown refuses the phone: it is paired again in place.
                if matches!(self.route, Route::Space { server: shown, .. } if shown == server) {
                    self.route = Route::Home;
                    self.repair = Some(server);
                }
            }
            Event::Incompatible { server: theirs, client } => {
                remote.up = false;
                remote.down = Some(if theirs > client { "wheeld is newer than this app".into() } else { "wheeld is older than this app".into() });
            }
            Event::Message(message) => self.on_message(server, &message),
            Event::Refused { op } => log::error!("wheel-ios: wheeld does not offer {op}"),
            Event::DrawAlone { .. } => {}
        }
        cx.notify();
    }

    /// Wait for the page's answer to render or inspect `id` from `server`, or refuse it now: the phone shows no page there.
    fn answer_asked(&mut self, server: usize, id: u64, asked: bool) {
        if asked {
            self.render_asks.insert(id, server);
        } else {
            self.remotes[server].send(&ClientMsg::RenderRefused { id, message: "not shown".into() });
        }
    }

    fn on_message(&mut self, server: usize, message: &ServerMsg) {
        if self.on_folders(server, message) || self.on_files_message(server, message) || self.on_links_message(server, message) || self.on_gear_message(server, message) {
            return;
        }
        let remote = &mut self.remotes[server];
        // A `status` lists every waiting request and also carries the layout, so this comes first.
        let perms_changed = wheel_gpui_core::perms::follow(&mut remote.perms, message);
        if let Some(fresh) = layout::parse_layout(message) {
            if let ServerMsg::Status { host, agents, .. } = message {
                remote.agents = agents.clone();
                remote.host_name = Some(host.name.clone()).filter(|n| !n.is_empty());
                remote.platform = host.platform.clone();
                remote.offer = message.offer();
            }
            // A `status` reply carries every status; a `spaces` broadcast carries none.
            let mut fresh = fresh;
            if !matches!(message, ServerMsg::Status { .. }) {
                fresh.keep_statuses(&remote.layout.spaces);
            }
            remote.layout = fresh;
            self.open_start(server);
            self.keep_route();
            self.sync_plugins();
            return;
        }
        match message {
            ServerMsg::Created { req, id, .. } if self.made.get(req).is_some_and(|(s, _)| *s == server) => {
                let (_, then) = self.made.remove(req).expect("checked");
                self.menu_reqs.remove(req);
                self.made_pane(server, id, then);
                self.open_start(server);
                self.sync_plugins();
            }
            ServerMsg::Created { req, id, .. } if self.opening == Some((server, *req)) => {
                self.opening = None;
                self.start = Start { space: Some(id.clone()), pane: None };
                self.open_start(server);
                self.sync_plugins();
            }
            ServerMsg::StatusChanged { space, pane, status, space_status } => {
                layout::apply_status(&mut remote.layout.spaces, space, pane.as_deref(), status.clone(), space_status.clone());
            }
            ServerMsg::Settings { req, space, settings } => {
                // A space's terminals draw from its `terminal.*` settings.
                if let Some(space) = space {
                    self.term_looks.insert(plugin_key(server, space), wheel_gpui_core::terminal::Look::from_settings(settings));
                    self.link_settings_in(server, space, settings);
                }
                // A broadcast may change every other space's resolved list: ask for each again.
                if req.is_none() {
                    let prefix = format!("{server}/");
                    let held: Vec<String> = self.term_looks.keys().filter_map(|k| k.strip_prefix(&prefix)).filter(|s| Some(*s) != space.as_deref()).map(str::to_owned).collect();
                    for space in held {
                        self.ask_settings(server, space);
                    }
                }
            }
            ServerMsg::Plugins { req, plugins } if self.picker_reqs.contains_key(req) => self.on_listing(*req, Some(plugins.clone()), None, None),
            ServerMsg::Artifacts { req, artifacts, .. } if self.picker_reqs.contains_key(req) => self.on_listing(*req, None, Some(artifacts.clone()), None),
            ServerMsg::Error { req: Some(req), message, .. } if self.picker_reqs.contains_key(req) => self.on_listing(*req, None, None, Some(message.clone())),
            // `wheel pane shot|eval|dom|record --on phone`: a browser or web pane's page this phone keeps.
            ServerMsg::RenderPane { id, pane, full } => {
                let asked = !self.render_asks.contains_key(id) && crate::web::render(*id, &plugin_key(server, pane), *full);
                self.answer_asked(server, *id, asked);
            }
            ServerMsg::InspectPane { id, pane, action, arg } => {
                let asked = !self.render_asks.contains_key(id) && crate::web::inspect(*id, &plugin_key(server, pane), action, arg.as_deref());
                self.answer_asked(server, *id, asked);
            }
            ServerMsg::Opened { req, url, .. } if self.browser_reqs.contains_key(req) => {
                self.browser_reply(*req, Some(url), None);
            }
            ServerMsg::Error { req: Some(req), message, .. } if self.browser_reqs.contains_key(req) => {
                self.browser_reply(*req, None, Some(message));
            }
            ServerMsg::PaneInfo { pane, fields, .. } => {
                remote.pane_info.insert(pane.clone(), fields.clone());
            }
            ServerMsg::Error { req: Some(req), message, .. } if self.menu_reqs.remove(req) => {
                log::info!("wheel-ios: refused: {message}");
                crate::native::alert("refused", "Not done", message, false, None, &[crate::native::AlertButton { id: "ok", title: "OK", style: 1 }]);
            }
            _ if perms_changed => {}
            _ if self.on_agent_message(server, message) => {}
            _ => self.on_plugin_message(server, message),
        }
    }

    /// The launch's space or pane, once its server lists it.
    fn open_start(&mut self, server: usize) {
        let remote = &self.remotes[server];
        let found = match (&self.start.space, &self.start.pane) {
            (_, Some(pane)) => remote.layout.spaces.iter().find_map(|s| Self::pages(s).iter().position(|l| &l.id == pane).map(|i| (s.id.clone(), i))),
            (Some(space), None) => remote.space(space).map(|s| (s.id.clone(), 0)),
            (None, None) => return,
        };
        if let Some((space, page)) = found {
            self.start = Start::default();
            self.ask_settings(server, space.clone());
            self.route = Route::Space { server, space, page };
            self.report_view();
        }
    }

    /// A shown space that closed returns home; a page past the last pane moves to the last.
    fn keep_route(&mut self) {
        if let Route::Space { server, space, page } = &mut self.route {
            match self.remotes.get(*server).and_then(|r| r.space(space)) {
                None => self.route = Route::Home,
                Some(s) => {
                    let n = Self::page_count(s);
                    if *page >= n {
                        *page = n.saturating_sub(1);
                    }
                }
            }
        }
    }

    /// Connect to `endpoint` and keep it as a server of this app.
    pub fn add_remote(&mut self, id: String, label: String, endpoint: Endpoint, cx: &mut Context<Self>) {
        log::info!("wheel-ios: connecting to {label} ({})", endpoint.server());
        let connection = Connection::open(endpoint.clone());
        let (out, mut events) = connection.subscribe();
        let index = self.remotes.len();
        let (term_events, mut term_stream) = futures::channel::mpsc::unbounded();
        self.remotes.push(Remote { id, label, endpoint, out: Some(out), up: false, down: Some("connecting".into()), layout: Layout::default(), host_name: None, platform: String::new(), offer: None, perms: vec![], agents: vec![], pane_info: HashMap::new(), term_events, connection: Some(connection), refused: None, forgotten: false });
        self.order.push(index);
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                if this.update(cx, |phone: &mut Phone, cx| phone.on_event(index, event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while let Some((term, stream, event)) = term_stream.next().await {
                let alive = this.update(cx, |phone: &mut Phone, cx| {
                    phone.term_event(index, &term, stream, event);
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Open the pairing screen (with no server kept, it is the whole app).
    /// `adding`: opened from home beside the hosts kept, so it can be cancelled.
    pub fn open_pairing(&mut self, adding: bool, window: &mut Window, cx: &mut Context<Self>) {
        let phone = cx.entity().downgrade();
        self.pair = Some(cx.new(|cx| crate::pair::PairScreen::new(phone, adding, window, cx)));
        cx.notify();
    }

    /// The pairing screen paired: keep the server and close the screen.
    pub fn paired(&mut self, server: servers::Server, cx: &mut Context<Self>) {
        self.pair = None;
        if self.remotes.iter().any(|r| r.id == server.id && !r.forgotten) {
            return cx.notify();
        }
        match servers::endpoint(&server, None) {
            Ok(endpoint) => self.add_remote(server.id.clone(), server.label.clone(), endpoint, cx),
            Err(e) => log::error!("wheel-ios: no endpoint for {}: {e:#}", server.label),
        }
        cx.notify();
    }
}

/// A plugin host's key: its server's index and the pane's id, so two servers' `p1` differ.
pub fn plugin_key(server: usize, pane: &str) -> String {
    format!("{server}/{pane}")
}

/// The pane id inside a plugin host's key.
pub fn key_pane(key: &str) -> &str {
    key.split_once('/').map_or(key, |(_, p)| p)
}

impl Render for Phone {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.controls.enter(wheel_plugin_view::scoped::SHELL);
        crate::native::begin_frame();
        crate::web::begin_frame(crate::web::blocked(self));
        if self.follow(window) {
            window.request_animation_frame();
        }
        self.sync_terms(window);
        self.sync_webs();
        self.sync_agents();
        self.tick_files(cx);
        self.tick_links();
        // A check's hook: `WHEEL_IOS_GEAR` opens the gear and walks its pages once a server is up
        // or has refused this phone.
        if self.start_gear.is_some() && self.order.iter().any(|&s| self.remotes[s].up || self.remotes[s].refused.is_some()) {
            let hook = self.start_gear.take().unwrap_or_default();
            self.gear_hook(&hook, cx);
        }
        // A server that refuses this phone is paired again on the pairing screen.
        if let Some(server) = self.repair.filter(|_| self.pair.is_none()) {
            let (phone, name) = (cx.entity().downgrade(), self.remotes[server].name().to_owned());
            self.pair = Some(cx.new(|cx| crate::pair::PairScreen::new(phone, false, window, cx).again(server, name)));
        }
        if self.start_typed.is_some() {
            self.type_when_attached(window, cx);
        }
        let screens = self.screens(window, cx);
        let sheet = self.sheet_layer(window, cx);
        self.ask_images(cx);
        div().relative().size_full().overflow_hidden().text_color(rgb(racks::TEXT_PRIMARY)).children(screens).children(sheet)
    }
}

impl Phone {
    /// The screen that shows, and the one being left while the new one takes its place.
    fn screens(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        use crate::motion::Move;
        let w = window.viewport_size().width.as_f32();
        // A space's screen paints its own background, leaving a web page's place see-through.
        let layer = |name: &'static str, in_space: bool, x: f32, shown: f32, el: gpui::AnyElement| {
            div().id(name).absolute().top_0().left(px(x)).w(px(w)).h_full().opacity(shown).when(!in_space, |d| d.bg(rgb(racks::BG_LIST))).child(el).into_any_element()
        };
        let place = self.place();
        let el = self.screen(window, cx);
        let Some((mut left, how, p)) = self.motion.leaving() else { return vec![layer(place.name(), place.in_space(), 0., 1., el)] };
        let (name, in_space) = (left.name(), left.in_space());
        let name = if name == place.name() { "screen being left" } else { name };
        self.swap_place(&mut left);
        self.motion.alone = true;
        let old = self.screen(window, cx);
        self.motion.alone = false;
        self.swap_place(&mut left);
        // Side by side, never one over the other: a web page shows through its screen.
        let (new_x, old_x) = match how {
            Move::Push { forward } => {
                let x = (p * w).round();
                if forward { (w - x, -x) } else { (x - w, x) }
            }
            Move::Fade { .. } => (0., 0.),
        };
        let (new_shown, old_shown) = match how {
            Move::Push { .. } => (1., 1.),
            Move::Fade { opening: true } => (p, 1.),
            Move::Fade { opening: false } => (1., 1. - p),
        };
        let new = layer(place.name(), place.in_space(), new_x, new_shown, el);
        let old = layer(name, in_space, old_x, old_shown, old);
        // The screen being left would act on the new screen's state, so no tap reaches either until the move ends.
        let cover = div().id("screens moving").absolute().inset_0().occlude().into_any_element();
        if how == (Move::Fade { opening: false }) { vec![new, old, cover] } else { vec![old, new, cover] }
    }

    /// The screen the state asks for.
    fn screen(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        if let Some(pair) = &self.pair {
            return pair.clone().into_any_element();
        }
        match self.route.clone() {
            _ if self.overview.is_some() => self.overview_screen(window, cx).into_any_element(),
            Route::Home => self.home(window, cx).into_any_element(),
            Route::Space { server, space, page } => self.space_screen(server, &space, page, window, cx).into_any_element(),
        }
    }
}

/// Opens the app's window: the kept servers connect, a pairing code (`WHEEL_IOS_PAIR`) or a local
/// listener (`WHEEL_IOS_URL`, `WHEEL_IOS_TOKEN`) adds one, and with none the pairing screen shows.
pub fn open(cx: &mut App, start: Start, typed: Option<String>, pair: Option<String>, local: Option<(String, String)>) {
    wheel_plugin_view::init(cx);
    if let Err(e) = cx.text_system().add_fonts(wheel_views::terminal::fonts()) {
        log::error!("wheel-ios: the terminal's fonts: {e:#}");
    }
    gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
    // The root paints nothing, so a web page behind the see-through window shows where a screen leaves room for it.
    gpui_component::Theme::global_mut(cx).colors.background = gpui::transparent_black();
    gpui_component::Theme::global_mut(cx).highlight_theme = std::sync::Arc::new(wheel_views::editor::highlight_theme());
    cx.spawn(async move |cx| {
        let found = cx.background_spawn(async move { kept_endpoints(pair, local) }).await;
        cx.update(|cx| show(cx, start, typed, found))
    })
    .detach();
}

/// The servers to connect to, read (and paired) off the main thread: `(id, label, endpoint)`.
fn kept_endpoints(pair: Option<String>, local: Option<(String, String)>) -> Vec<(String, String, Endpoint)> {
    let mut out = vec![];
    if let Some((url, token)) = local {
        let dir = std::env::temp_dir().join("wheel");
        let token_file = dir.join("token");
        match std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&token_file, &token)).map_err(anyhow::Error::from).and_then(|()| Endpoint::new(&url, &token_file)) {
            Ok(endpoint) => out.push(("local".into(), url, endpoint)),
            Err(e) => log::error!("wheel-ios: local listener {url}: {e:#}"),
        }
    }
    let file = servers::default_file();
    if let Some(code) = pair {
        match servers::pair(&file, &code, DEVICE_NAME, None) {
            Ok(server) => log::info!("wheel-ios: paired with {} ({})", server.label, server.id),
            Err(e) => log::error!("wheel-ios: pairing with the launch code: {e:#}"),
        }
    }
    match servers::read(&file) {
        Ok(list) => {
            for server in list.iter().filter(|s| s.enabled) {
                match servers::endpoint(server, None) {
                    Ok(endpoint) => out.push((server.id.clone(), server.label.clone(), endpoint)),
                    Err(e) => log::error!("wheel-ios: no endpoint for {}: {e:#}", server.label),
                }
            }
        }
        Err(e) => log::info!("wheel-ios: no server list at {}: {e:#}", file.display()),
    }
    out
}

fn show(cx: &mut App, start: Start, typed: Option<String>, found: Vec<(String, String, Endpoint)>) {
    // See-through where GPUI paints nothing: the browser and web pages lie behind it (`web.rs`).
    let options = WindowOptions { window_background: gpui::WindowBackgroundAppearance::Transparent, ..Default::default() };
    cx.open_window(options, move |window, cx| {
        let phone = cx.new(|cx: &mut Context<Phone>| {
            let mut phone = Phone {
                remotes: vec![],
                order: vec![],
                repair: None,
                route: Route::Home,
                start,
                start_typed: typed,
                pair: None,
                search: None,
                folded: Default::default(),
                swipe: Default::default(),
                opening: None,
                terms: HashMap::new(),
                chats: HashMap::new(),
                drawn: Rc::default(),
                highlights: Default::default(),
                diagrams: Default::default(),
                charts: Default::default(),
                term_looks: HashMap::new(),
                term_focus: cx.focus_handle(),
                ctrl_armed: false,
                plugins: PluginHosts::default(),
                plugin_servers: HashMap::new(),
                controls: Rc::default(),
                symbols: Default::default(),
                tiles: Default::default(),
                images: ImageState::default(),
                next_req: 0,
                sheet: None,
                start_sheet: std::env::var("WHEEL_IOS_SHEET").ok().filter(|s| !s.is_empty()),
                start_gear: std::env::var("WHEEL_IOS_GEAR").ok().filter(|s| !s.is_empty()),
                panes_open: false,
                show_backgrounded: false,
                menu_reqs: Default::default(),
                made: Default::default(),
                tray_open: None,
                pickers: Default::default(),
                picker_reqs: Default::default(),
                folders: Default::default(),
                overview: None,
                browsers: HashMap::new(),
                address_fields: HashMap::new(),
                browser_reqs: HashMap::new(),
                render_asks: HashMap::new(),
                files: Default::default(),
                gear: Default::default(),
                links: Default::default(),
                motion: Default::default(),
                start_menu: std::env::var("WHEEL_IOS_MENU").ok().map(|s| s.split(',').map(str::to_owned).filter(|s| !s.is_empty()).collect()).unwrap_or_default(),
            };
            // The app is in front again: iOS may have ended its sockets, or the Mac given up on them.
            cx.observe_window_activation(window, |phone, window, _| {
                if window.is_window_active() {
                    log::info!("wheel-ios: in front, checking each link");
                    phone.remotes.iter().filter_map(|r| r.connection.as_ref()).for_each(Connection::wake);
                }
            })
            .detach();
            // What the person picks in a UIKit menu or alert comes back here.
            let mut picks = crate::native::start();
            cx.spawn_in(window, async move |this, cx| {
                while let Some(picked) = picks.next().await {
                    if this.update_in(cx, |phone, window, cx| phone.on_picked(picked, window, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
            // What the browser and web pages say: a browser's state, typed text, console lines.
            let mut webs = crate::web::start();
            cx.spawn_in(window, async move |this, cx| {
                while let Some(frame) = webs.next().await {
                    if this.update(cx, |phone, cx| phone.on_web_frame(frame, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
            // A check's hook: `WHEEL_IOS_HOLD=x,y[,item]` asks the long-press menus' delegate what a hold there opens, and picks `item`.
            let hold = std::env::var("WHEEL_IOS_HOLD").unwrap_or_default();
            let mut parts = hold.split(',').map(str::trim);
            if let (Some(Ok(x)), Some(Ok(y))) = (parts.next().map(str::parse::<f64>), parts.next().map(str::parse::<f64>)) {
                let item = parts.next().map(str::to_owned);
                cx.spawn(async move |_, cx| {
                    cx.background_executor().timer(std::time::Duration::from_secs(6)).await;
                    crate::native::probe_hold(x, y, item.as_deref());
                })
                .detach();
            }
            for (id, label, endpoint) in found {
                phone.add_remote(id, label, endpoint, cx);
            }
            if phone.remotes.is_empty() {
                phone.open_pairing(false, window, cx);
            }
            // A check's hook: Add Remote Host with `<address>` typed and submitted, and `|scan` pressing Scan.
            if let Ok(typed) = std::env::var("WHEEL_IOS_ADD_HOST") {
                phone.open_pairing(true, window, cx);
                if let Some(pair) = phone.pair.clone() {
                    let (address, scan) = typed.split_once('|').map_or((typed.as_str(), false), |(a, s)| (a, s == "scan"));
                    pair.update(cx, |screen, cx| screen.typed(address, scan, window, cx));
                }
            }
            phone
        });
        cx.new(|cx| Root::new(phone, window, cx))
    })
    .map(|_| ())
    .unwrap_or_else(|e| log::error!("wheel-ios: open the window: {e:#}"));
    cx.activate(true);
}
