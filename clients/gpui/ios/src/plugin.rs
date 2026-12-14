//! One plugin pane of a wheeld, drawn full screen by wheel-plugin-view: the pane's script comes
//! from wheeld (`plugin_source`), its feeds and actions go over the same socket.
use futures::StreamExt as _;
use gpui::{
    App, AppContext as _, Context, IntoElement, ParentElement as _, Render, Styled as _, Window,
    WindowOptions, div, prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::Root;
use std::rc::Rc;
use wheel_gpui_core::daemon::{self, Connection, Endpoint, Event, Outbox};
use wheel_luau::{pane::Effect, same_params};
use wheel_plugin_view::{
    Control, DrawActions as _, ImageState, images::{self, Load}, PluginClient, PluginHost, PluginHosts, Scoped, Symbols,
};
use wheel_proto::{ClientMsg, ServerMsg};

/// Where to reach wheeld and which pane to show.
pub struct Target {
    pub server: Server,
    /// The plugin pane's id in that wheeld.
    pub pane: String,
}

/// Which wheeld the screen connects to.
pub enum Server {
    /// wheeld's local listener (`ws://host:port/ws`) and the token in its token file.
    Local { url: String, token: String },
    /// The wheeld whose pairing code (`wheel remote pair`) this is: paired over its remote listener
    /// and kept in the app's server list, so a later launch needs no code.
    Pair(String),
    /// The first server the app's list keeps.
    Kept,
}

/// The file holding the plugin pane last shown, beside the app's server list.
fn pane_file() -> std::path::PathBuf {
    wheel_gpui_core::servers::default_file().with_file_name("plugin-pane")
}

/// The plugin pane last shown, if any.
pub fn kept_pane() -> Option<String> {
    let pane = std::fs::read_to_string(pane_file()).ok()?;
    Some(pane.trim().to_owned()).filter(|p| !p.is_empty())
}

/// Keep `pane` as the one a launch with no variables shows.
pub fn keep_pane(pane: &str) {
    let file = pane_file();
    let kept = file
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&file, pane));
    if let Err(e) = kept {
        log::error!("wheel-ios: keeping pane {pane} in {}: {e}", file.display());
    }
}

/// The name this app pairs as, which `wheel remote devices` lists.
const DEVICE_NAME: &str = "iPhone (GPUI)";

impl Server {
    /// The endpoint to dial. Pairing blocks on the network: call it off the main thread.
    fn endpoint(self) -> anyhow::Result<Endpoint> {
        use anyhow::Context as _;
        use wheel_gpui_core::servers;
        match self {
            Server::Local { url, token } => {
                let dir = std::env::temp_dir().join("wheel");
                let token_file = dir.join("token");
                std::fs::create_dir_all(&dir)?;
                std::fs::write(&token_file, &token)?;
                Endpoint::new(&url, &token_file)
            }
            Server::Pair(code) => {
                let server = servers::pair(&servers::default_file(), &code, DEVICE_NAME, None)?;
                log::info!("wheel-ios: paired with {} ({})", server.label, server.id);
                servers::endpoint(&server, None)
            }
            Server::Kept => {
                let file = servers::default_file();
                let list = servers::read(&file)?;
                let server = list
                    .iter()
                    .find(|s| s.enabled)
                    .with_context(|| format!("no server is kept in {}: launch with WHEEL_IOS_PAIR", file.display()))?;
                servers::endpoint(server, None)
            }
        }
    }
}

struct PluginScreen {
    plugins: PluginHosts<()>,
    controls: Rc<Scoped<Control>>,
    symbols: Symbols,
    images: ImageState,
    /// Where page images are fetched from (`GET /file` on the same wheeld).
    endpoint: Endpoint,
    pane: String,
    out: Outbox,
    up: bool,
    next_req: u64,
    /// What the screen says while the page has not drawn: the link's state.
    status: String,
}

impl PluginScreen {
    fn req(&mut self) -> u64 {
        self.next_req += 1;
        self.next_req
    }

    fn send(&self, message: &ClientMsg) {
        if self.up {
            let _ = self.out.send(daemon::frame(message));
        }
    }

    fn request_source(&mut self) {
        let req = self.req();
        let pane = self.pane.clone();
        if let Some(host) = self.plugins.get_mut(&pane) {
            host.source_req = Some(req);
        }
        self.send(&ClientMsg::PluginSource {
            req: Some(req),
            pane,
        });
    }

    /// The link came up: wheeld knows nothing this screen asked before, so the script is asked
    /// for again and every feed it reads is subscribed again.
    fn link_up(&mut self) {
        self.up = true;
        self.images.reconnected();
        self.status = format!("connected, loading {}", self.pane);
        self.request_source();
        let pane = self.pane.clone();
        let feeds = self.plugins[&pane].pane.feeds();
        for (feed, params) in feeds {
            let req = self.req();
            self.plugins
                .get_mut(&pane)
                .unwrap()
                .feed_reqs
                .insert(req, (feed.clone(), params.clone()));
            self.send(&ClientMsg::FeedSubscribe {
                req: Some(req),
                pane: pane.clone(),
                feed,
                params,
            });
        }
    }

    fn link_down(&mut self, reason: &str) {
        self.up = false;
        self.status = format!("no connection to wheeld: {reason}");
        if let Some(host) = self.plugins.get_mut(&self.pane) {
            host.source_req = None;
            host.feed_reqs.clear();
            for action in std::mem::take(&mut host.action_reqs).into_values() {
                host.pane
                    .action_failed(&action, "lost the connection to wheeld");
            }
        }
    }

    fn on_message(&mut self, message: &ServerMsg) {
        let pane = self.pane.clone();
        let Some(host) = self.plugins.get_mut(&pane) else {
            return;
        };
        match message {
            ServerMsg::PluginSource {
                req,
                pane: p,
                chunk,
                source,
                modules,
                ..
            } if *p == pane => {
                if req.is_some() && *req == host.source_req {
                    host.source_req = None;
                }
                log::info!("wheel-ios: {pane} runs {chunk}");
                host.pane
                    .load(source, modules.clone().into_iter().collect(), chunk);
            }
            ServerMsg::FeedUpdate {
                req,
                pane: p,
                feed,
                params,
                value,
                patch,
                stale,
            } if *p == pane => {
                let asked = req.is_some_and(|r| host.feed_reqs.contains_key(&r));
                if !asked
                    && !host
                        .pane
                        .feeds()
                        .iter()
                        .any(|(f, ps)| f == feed && same_params(ps, params))
                {
                    return;
                }
                if let Some(req) = req {
                    host.feed_reqs.remove(req);
                }
                host.pane
                    .feed_update(feed, params, value.as_ref(), patch.as_ref(), *stale);
            }
            ServerMsg::PluginAction {
                req,
                pane: p,
                result,
                ..
            } if *p == pane => {
                let Some(action) = host.action_reqs.remove(req) else {
                    return;
                };
                host.pane.action_result(&action, result.clone());
            }
            ServerMsg::Error {
                req: Some(req),
                message,
                ..
            } => {
                if let Some(action) = host.action_reqs.remove(req) {
                    host.pane.action_failed(&action, message);
                } else if let Some((feed, params)) = host.feed_reqs.remove(req) {
                    host.pane.feed_failed(&feed, &params, message);
                } else if host.source_req == Some(*req) {
                    host.source_req = None;
                    log::error!("wheel-ios: {pane}'s script: {message}");
                    host.pane.fail_message(message);
                } else {
                    return;
                }
            }
            _ => return,
        }
        self.drain_plugin(&pane);
    }

    fn on_event(&mut self, event: Event) {
        match event {
            Event::Up(_) => self.link_up(),
            Event::Down(reason) => self.link_down(&reason),
            Event::Incompatible { server, client } => {
                self.link_down(&format!("wheeld speaks level {server}, this app {client}"))
            }
            Event::Message(message) => self.on_message(&message),
            Event::Refused { op } => log::error!("wheel-ios: wheeld does not offer {op}"),
            Event::DrawAlone { .. } => {}
        }
    }
}

impl PluginScreen {
    /// Fetch from wheeld the page images the last frame found, as the Mac client does.
    fn ask_images(&mut self, cx: &mut Context<Self>) {
        let asks: Vec<(String, String)> = self.images.asks.borrow_mut().drain(..).collect();
        if !self.up {
            // Asked again once the link is up.
            let mut loads = self.images.loads.borrow_mut();
            for key in asks {
                loads.remove(&key);
            }
            return;
        }
        for key in asks {
            let unless = match self.images.loads.borrow().get(&key) {
                Some(Load::Loaded { version, .. }) => version.clone(),
                _ => None,
            };
            let ask = wheel_proto::fetch::Ask {
                path: key.1.clone(),
                cwd: (!key.0.is_empty()).then(|| key.0.clone()),
                unless,
                range: None,
                pane: None,
                any: false,
            };
            self.images.fetching.insert(key.clone());
            let (endpoint, connection) = (self.endpoint.clone(), self.images.connection);
            cx.spawn(async move |this, cx| {
                let answer = cx
                    .background_spawn(async move { endpoint.fetch(&ask) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.images.connection == connection {
                        this.on_image(key, answer);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn on_image(&mut self, key: (String, String), answer: Result<wheel_proto::fetch::Reply, String>) {
        self.images.fetching.remove(&key);
        if matches!(&answer, Ok(reply) if reply.status == 304) {
            return;
        }
        let load = images::loaded(&key.1, answer);
        match &load {
            Load::Loaded { width, height, bytes, .. } => {
                log::info!("wheel-ios: page image {}: {width}x{height}, {bytes} bytes", key.1)
            }
            Load::Failed { error, .. } => log::error!("wheel-ios: page image {}: {error}", key.1),
            Load::Waiting => {}
        }
        self.images.loads.borrow_mut().insert(key, load);
        self.plugins.mark_all();
    }
}

impl PluginClient for PluginScreen {
    type Native = ();

    fn plugins(&self) -> &PluginHosts<()> {
        &self.plugins
    }
    fn plugins_mut(&mut self) -> &mut PluginHosts<()> {
        &mut self.plugins
    }
    fn controls(&self) -> &Rc<Scoped<Control>> {
        &self.controls
    }
    fn symbols(&self) -> &Symbols {
        &self.symbols
    }
    fn rasterize_symbol(name: &str, size: f64, rgba: [f64; 4]) -> Option<(Vec<u8>, f64, f64)> {
        crate::symbols::symbol(name, size, rgba)
    }
    fn images(&self) -> &ImageState {
        &self.images
    }

    /// Sends what the script asked for since it last ran: feed changes and actions. A Button's
    /// copy goes nowhere yet: there is no pasteboard stand-in.
    fn drain_plugin(&mut self, pane: &str) {
        loop {
            let Some(effects) = self.plugins.get_mut(pane).map(|h| h.pane.take_effects()) else {
                return;
            };
            if effects.is_empty() {
                return;
            }
            for effect in effects {
                match effect {
                    Effect::Feeds {
                        subscribe,
                        unsubscribe,
                    } => {
                        for (feed, params) in unsubscribe {
                            let still_read = self.plugins.get(pane).is_some_and(|h| {
                                h.pane
                                    .feeds()
                                    .iter()
                                    .any(|(f, p)| *f == feed && same_params(p, &params))
                            });
                            if !still_read {
                                self.send(&ClientMsg::FeedUnsubscribe {
                                    req: None,
                                    pane: pane.into(),
                                    feed,
                                    params,
                                });
                            }
                        }
                        for (feed, params) in subscribe {
                            if !self.up {
                                continue;
                            }
                            let req = self.req();
                            self.plugins
                                .get_mut(pane)
                                .unwrap()
                                .feed_reqs
                                .insert(req, (feed.clone(), params.clone()));
                            self.send(&ClientMsg::FeedSubscribe {
                                req: Some(req),
                                pane: pane.into(),
                                feed,
                                params,
                            });
                        }
                    }
                    Effect::Action { name, args } => {
                        if self.up {
                            let req = self.req();
                            self.plugins
                                .get_mut(pane)
                                .unwrap()
                                .action_reqs
                                .insert(req, name.clone());
                            self.send(&ClientMsg::PluginAction {
                                req: Some(req),
                                pane: pane.into(),
                                action: name,
                                args,
                            });
                        } else {
                            self.plugins
                                .get_mut(pane)
                                .unwrap()
                                .pane
                                .action_failed(&name, "no connection to wheeld");
                        }
                    }
                    Effect::Copy(_) => {}
                }
            }
        }
    }
    fn flush_plugin_copies(&mut self, _cx: &mut App) {}
    fn focus_pane(&mut self, _key: &str) {}
    fn keyboard_pane(&self) -> Option<&str> {
        Some(&self.pane)
    }
    fn log(&mut self, line: String) {
        log::info!("{line}");
    }
    fn frames(&self) -> u64 {
        0
    }
}

impl Render for PluginScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.controls.enter(wheel_plugin_view::scoped::SHELL);
        let safe = window.safe_area_insets();
        let viewport = window.viewport_size();
        let w = (viewport.width - safe.left - safe.right).as_f32();
        let h = (viewport.height - safe.top - safe.bottom).as_f32();
        let pane = self.pane.clone();
        let page = self.plugin_element(&pane, w, h, window, cx);
        self.ask_images(cx);
        let loaded = self
            .plugins
            .get(&pane)
            .is_some_and(|h| h.pane.tree.root().is_some());
        div()
            .size_full()
            .bg(rgb(wheel_gpui_core::racks::BG_PANE))
            .pt(safe.top)
            .pb(safe.bottom)
            .pl(safe.left)
            .pr(safe.right)
            .when(!loaded, |d| {
                d.child(
                    div()
                        .p(px(16.))
                        .text_color(rgb(wheel_gpui_core::racks::TEXT_SECONDARY))
                        .child(self.status.clone()),
                )
            })
            .children(page)
    }
}

/// Opens a window showing `target`'s pane, and the connection that feeds it.
pub fn open(cx: &mut App, target: Target) {
    wheel_plugin_view::init(cx);
    gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
    let Target { server, pane } = target;
    cx.spawn(async move |cx| {
        match cx.background_spawn(async move { server.endpoint() }).await {
            Ok(endpoint) => cx.update(|cx| show(cx, endpoint, pane)),
            Err(e) => log::error!("wheel-ios: no endpoint for pane {pane}: {e:#}"),
        }
    })
    .detach();
}

fn show(cx: &mut App, endpoint: Endpoint, pane: String) {
    log::info!("wheel-ios: connecting to {} for pane {pane}", endpoint.server());
    let connection = Connection::open(endpoint.clone());
    let (out, mut events) = connection.subscribe();
    cx.open_window(WindowOptions::default(), move |window, cx| {
        let mut plugins = PluginHosts::default();
        plugins.insert(pane.clone(), PluginHost::default());
        let screen = cx.new(|cx: &mut Context<PluginScreen>| {
            cx.spawn(async move |this, cx| {
                while let Some(event) = events.next().await {
                    let alive = this.update(
                        cx,
                        |screen: &mut PluginScreen, cx: &mut Context<PluginScreen>| {
                            screen.on_event(event);
                            cx.notify();
                        },
                    );
                    if alive.is_err() {
                        break;
                    }
                }
            })
            .detach();
            PluginScreen {
                plugins,
                controls: Rc::default(),
                symbols: Default::default(),
                images: ImageState::default(),
                endpoint,
                pane,
                out,
                up: false,
                next_req: 0,
                status: "connecting to wheeld".into(),
            }
        });
        // The connection lives as long as the window: dropping it would only drop a sender clone.
        let _ = &connection;
        cx.new(|cx| Root::new(screen, window, cx))
    })
    .map(|_| ())
    .unwrap_or_else(|e| log::error!("wheel-ios: open the window: {e:#}"));
    cx.activate(true);
}
