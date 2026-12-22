//! The phone's plugin panes, drawn by wheel-plugin-view: each pane's script comes from its wheeld
//! (`plugin_source`), its feeds and actions go over that wheeld's socket. A host is keyed by
//! `app::plugin_key`, so two servers' panes with one id stay apart.
use crate::app::{Phone, key_pane, plugin_key};
use gpui::{App, AppContext as _, Context};
use std::rc::Rc;
use wheel_luau::{pane::Effect, same_params};
use wheel_plugin_view::{
    Control, ImageState, PluginClient, PluginHosts, Scoped, Symbols,
    images::{self, Load},
};
use wheel_proto::{ClientMsg, ServerMsg};

impl Phone {
    fn plugin_send(&self, key: &str, message: &ClientMsg) -> bool {
        match self.plugin_servers.get(key).and_then(|s| self.remotes.get(*s)) {
            Some(remote) if remote.up => {
                let _ = remote.out.send(wheel_gpui_core::daemon::frame(message));
                true
            }
            _ => false,
        }
    }

    pub(crate) fn request_source(&mut self, key: &str) {
        let req = self.req();
        let sent = self.plugin_send(key, &ClientMsg::PluginSource { req: Some(req), pane: key_pane(key).into() });
        if let Some(host) = self.plugins.get_mut(key) {
            host.source_req = sent.then_some(req);
        }
    }

    /// A host the screen no longer shows: its feeds are let go.
    pub(crate) fn drop_plugin(&mut self, key: &str) {
        let Some(host) = self.plugins.remove(key) else { return };
        for (feed, params) in host.pane.feeds() {
            self.plugin_send(key, &ClientMsg::FeedUnsubscribe { req: None, pane: key_pane(key).into(), feed, params });
        }
        self.plugin_servers.remove(key);
    }

    fn keys_of(&self, server: usize) -> Vec<String> {
        self.plugin_servers.iter().filter(|(_, s)| **s == server).map(|(k, _)| k.clone()).collect()
    }

    /// The link came up: wheeld knows nothing asked before, so every script is asked for again
    /// and every feed it reads is subscribed again.
    pub(crate) fn plugins_up(&mut self, server: usize) {
        self.images.reconnected();
        for key in self.keys_of(server) {
            self.request_source(&key);
            let feeds = self.plugins.get(&key).map(|h| h.pane.feeds()).unwrap_or_default();
            for (feed, params) in feeds {
                let req = self.req();
                if let Some(host) = self.plugins.get_mut(&key) {
                    host.feed_reqs.insert(req, (feed.clone(), params.clone()));
                }
                self.plugin_send(&key, &ClientMsg::FeedSubscribe { req: Some(req), pane: key_pane(&key).into(), feed, params });
            }
        }
    }

    pub(crate) fn plugins_down(&mut self, server: usize) {
        for key in self.keys_of(server) {
            if let Some(host) = self.plugins.get_mut(&key) {
                host.source_req = None;
                host.feed_reqs.clear();
                for action in std::mem::take(&mut host.action_reqs).into_values() {
                    host.pane.action_failed(&action, "lost the connection to wheeld");
                }
            }
        }
    }

    pub(crate) fn on_plugin_message(&mut self, server: usize, message: &ServerMsg) {
        let pane = match message {
            ServerMsg::PluginSource { pane, .. } | ServerMsg::FeedUpdate { pane, .. } | ServerMsg::PluginAction { pane, .. } => pane.clone(),
            ServerMsg::Error { req: Some(req), .. } => {
                let found = self.keys_of(server).into_iter().find(|k| {
                    self.plugins.get(k).is_some_and(|h| h.action_reqs.contains_key(req) || h.feed_reqs.contains_key(req) || h.source_req == Some(*req))
                });
                match found {
                    Some(key) => key_pane(&key).to_owned(),
                    None => return,
                }
            }
            _ => return,
        };
        let key = plugin_key(server, &pane);
        let Some(host) = self.plugins.get_mut(&key) else { return };
        match message {
            ServerMsg::PluginSource { req, chunk, source, modules, .. } => {
                if req.is_some() && *req == host.source_req {
                    host.source_req = None;
                }
                log::info!("wheel-ios: {pane} runs {chunk}");
                host.pane.load(source, modules.clone().into_iter().collect(), chunk);
            }
            ServerMsg::FeedUpdate { req, feed, params, value, patch, stale, .. } => {
                let asked = req.is_some_and(|r| host.feed_reqs.contains_key(&r));
                if !asked && !host.pane.feeds().iter().any(|(f, ps)| f == feed && same_params(ps, params)) {
                    return;
                }
                if let Some(req) = req {
                    host.feed_reqs.remove(req);
                }
                host.pane.feed_update(feed, params, value.as_ref(), patch.as_ref(), *stale);
            }
            ServerMsg::PluginAction { req, result, .. } => {
                let Some(action) = host.action_reqs.remove(req) else { return };
                host.pane.action_result(&action, result.clone());
            }
            ServerMsg::Error { req: Some(req), message, .. } => {
                if let Some(action) = host.action_reqs.remove(req) {
                    host.pane.action_failed(&action, message);
                } else if let Some((feed, params)) = host.feed_reqs.remove(req) {
                    host.pane.feed_failed(&feed, &params, message);
                } else if host.source_req == Some(*req) {
                    host.source_req = None;
                    log::error!("wheel-ios: {pane}'s script: {message}");
                    host.pane.fail_message(message);
                }
            }
            _ => return,
        }
        self.drain_plugin(&key);
    }

    /// Fetch from wheeld the page images the last frame found, as the Mac client does.
    pub(crate) fn ask_images(&mut self, cx: &mut Context<Self>) {
        let asks: Vec<(String, String)> = self.images.asks.borrow_mut().drain(..).collect();
        // Images come from the server of the pane on screen.
        let endpoint = self.shown_pane().and_then(|(s, _)| self.remotes.get(s)).filter(|r| r.up).map(|r| r.endpoint.clone());
        let Some(endpoint) = endpoint else {
            // Asked again once the link is up.
            let mut loads = self.images.loads.borrow_mut();
            for key in asks {
                loads.remove(&key);
            }
            return;
        };
        for key in asks {
            let unless = match self.images.loads.borrow().get(&key) {
                Some(Load::Loaded { version, .. }) => version.clone(),
                _ => None,
            };
            let ask = wheel_proto::fetch::Ask { path: key.1.clone(), cwd: (!key.0.is_empty()).then(|| key.0.clone()), unless, range: None, pane: None, any: false };
            self.images.fetching.insert(key.clone());
            let (endpoint, connection) = (endpoint.clone(), self.images.connection);
            cx.spawn(async move |this, cx| {
                let answer = cx.background_spawn(async move { endpoint.fetch(&ask) }).await;
                let _ = this.update(cx, |this, cx| {
                    if this.images.connection == connection {
                        this.on_image(key, answer, cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn on_image(&mut self, key: (String, String), answer: Result<wheel_proto::fetch::Reply, String>, cx: &mut Context<Self>) {
        self.images.fetching.remove(&key);
        if matches!(&answer, Ok(reply) if reply.status == 304) {
            return;
        }
        let load = images::loaded(&key.1, answer);
        if let Load::Failed { error, .. } = &load {
            log::error!("wheel-ios: page image {}: {error}", key.1);
        }
        let replaced = self.images.put(key, load);
        images::release(replaced, cx);
        self.plugins.mark_all();
    }
}

impl PluginClient for Phone {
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
    fn drain_plugin(&mut self, key: &str) {
        let pane = key_pane(key).to_owned();
        loop {
            let Some(effects) = self.plugins.get_mut(key).map(|h| h.pane.take_effects()) else { return };
            if effects.is_empty() {
                return;
            }
            for effect in effects {
                match effect {
                    Effect::Feeds { subscribe, unsubscribe } => {
                        for (feed, params) in unsubscribe {
                            let still_read = self.plugins.get(key).is_some_and(|h| h.pane.feeds().iter().any(|(f, p)| *f == feed && same_params(p, &params)));
                            if !still_read {
                                self.plugin_send(key, &ClientMsg::FeedUnsubscribe { req: None, pane: pane.clone(), feed, params });
                            }
                        }
                        for (feed, params) in subscribe {
                            let req = self.req();
                            if self.plugin_send(key, &ClientMsg::FeedSubscribe { req: Some(req), pane: pane.clone(), feed: feed.clone(), params: params.clone() })
                                && let Some(host) = self.plugins.get_mut(key)
                            {
                                host.feed_reqs.insert(req, (feed, params));
                            }
                        }
                    }
                    Effect::Action { name, args } => {
                        let req = self.req();
                        let sent = self.plugin_send(key, &ClientMsg::PluginAction { req: Some(req), pane: pane.clone(), action: name.clone(), args });
                        if let Some(host) = self.plugins.get_mut(key) {
                            if sent {
                                host.action_reqs.insert(req, name);
                            } else {
                                host.pane.action_failed(&name, "no connection to wheeld");
                            }
                        }
                    }
                    Effect::Copy(_) | Effect::CopyImage(_) | Effect::Reveal(_) => {}
                }
            }
        }
    }
    fn flush_plugin_copies(&mut self, _cx: &mut App) {}
    fn focus_pane(&mut self, _key: &str) {}
    fn keyboard_pane(&self) -> Option<&str> {
        None
    }
    fn log(&mut self, line: String) {
        log::info!("{line}");
    }
    fn frames(&self) -> u64 {
        0
    }
}
