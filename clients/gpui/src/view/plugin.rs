//! A plugin pane's script run by wheel-luau and fed on this window's own wheeld connection
//! (ADR-0056, ADR-0052): the source, its feeds and its actions travel as `plugin_source`,
//! `feed_subscribe`, `feed_update` and `plugin_action`, and `wheel-plugin-view` (`clients/gpui/plugin-view`) draws the tree. Every
//! plugin pane runs this way, and so does an agent pane shown as its `agent/view` page.
use super::timing;
use super::*;
use super::local_store;
use serde_json::Value as Json;
use wheel_luau::drive::{Plan, Shown};
use wheel_luau::pane::Effect;
use wheel_luau::same_params;


/// The plugin hosts as this client keeps them: each with its native embeds.
pub type PluginHosts = wheel_plugin_view::PluginHosts<super::plugin_embeds::NativeEmbeds>;
pub type PluginHost = wheel_plugin_view::PluginHost<super::plugin_embeds::NativeEmbeds>;
pub use wheel_plugin_view::host::{Entry, Pick, ScrollTo, fits_shows, takes_focus};

/// What a previewed pane's Button copied, waiting for the frame that puts it on the pasteboard.
pub(super) enum Copied {
    Text(String),
    /// The url of a picture, read through wheeld's image loader.
    Image(String),
}

/// The servers this app is connected to, which the client serves itself (docs/plugin-runtime.md, Other servers).
pub const SERVERS_FEED: &str = "wheel.servers";
/// The feed and the action that reach this pane's plugin on another of those servers.
pub const REMOTE: &str = "wheel.remote";
/// The action that shows a pane, on this server or another the client is connected to.
pub const SHOW: &str = "wheel.show";

/// The page reaches the Mac client through these: its hosts and caches, the keyboard, and the
/// AppKit pieces (SF Symbols, native embeds, menus, the colour panel, the share sheet).
impl wheel_plugin_view::PluginClient for Client {
    type Native = super::plugin_embeds::NativeEmbeds;

    fn plugins(&self) -> &PluginHosts {
        &self.plugins
    }
    fn plugins_mut(&mut self) -> &mut PluginHosts {
        &mut self.plugins
    }
    fn controls(&self) -> &Rc<super::scoped::Scoped<Control>> {
        &self.controls
    }
    fn symbols(&self) -> &Symbols {
        &self.symbols
    }
    fn rasterize_symbol(name: &str, size: f64, rgba: [f64; 4]) -> Option<(Vec<u8>, f64, f64)> {
        crate::appkit::images::symbol(name, size, rgba)
    }
    fn images(&self) -> &super::images::ImageState {
        &self.images
    }
    fn drain_plugin(&mut self, pane: &str) {
        Client::drain_plugin(self, pane)
    }
    fn flush_plugin_copies(&mut self, cx: &mut App) {
        Client::flush_plugin_copies(self, cx)
    }
    fn focus_pane(&mut self, key: &str) {
        Client::focus_pane(self, key)
    }
    fn plugin_selecting(&mut self, pane: &str) {
        self.selection = None;
        self.text_pane = Some(pane.to_owned());
        // A window row or a full-window view draws in no pane, so there is none to give the keyboard.
        if let Some(own) = super::links::link_pane(pane) {
            Client::focus_pane(self, own);
        }
    }
    fn keyboard_pane(&self) -> Option<&str> {
        self.focus.current.as_deref()
    }
    fn log(&mut self, line: String) {
        Client::log(self, line)
    }
    fn frames(&self) -> u64 {
        self.frames
    }
    fn sync_plugin_embeds(&mut self, pane: &str, width: f32, cx: &mut Context<Self>) {
        Client::sync_plugin_embeds(self, pane, width, cx)
    }
    fn draw_embed(d: &wheel_plugin_view::Draw<'_, Self>, n: &wheel_luau::tree::ViewNode, outer: wheel_plugin_view::Env, cx: &mut Context<Self>) -> gpui::AnyElement {
        Client::draw_native_embed(d, n, outer, cx)
    }
    fn plugin_open_menu(&mut self, pane: &str, items: Vec<Entry>, cx: &mut Context<Self>) {
        Client::plugin_open_menu(self, pane, items, cx)
    }
    fn plugin_open_link(&mut self, pane: &str, url: &str, keys: gpui::Modifiers, cx: &mut Context<Self>) {
        // A window row or a full-window view draws in no pane of the layout, so its link has no pane to open beside.
        match super::links::link_pane(pane) {
            Some(own) => self.open_page_link(own, url, super::links::held(&keys), cx),
            None => cx.open_url(url),
        }
    }
    fn plugin_color_open(&mut self, pane: &str, id: &str, cx: &mut Context<Self>) {
        Client::plugin_color_open(self, pane, id, cx)
    }
    fn plugin_share(&mut self, pane: &str, id: &str) {
        Client::plugin_share(self, pane, id)
    }
    fn plugin_pick_files(&mut self, pane: &str, id: &str, key: &str, multiple: bool, types: Vec<String>, cx: &mut Context<Self>) {
        Client::plugin_pick_files(self, pane, id, key, multiple, types, cx)
    }
    fn plugin_drop_target(pane: &str, id: &str, i: usize, wrapper: gpui::Div, el: gpui::AnyElement, cx: &mut Context<Self>) -> gpui::AnyElement {
        let key = drop_key(pane, id, i);
        super::composer::drop_target(Some(&key), false, |c, key, paths, at, cx| c.plugin_dropped(key, paths, at, cx), wrapper.child(el), cx).into_any_element()
    }
}

/// `entries` as AppKit's menu items, numbered as [`flatten`] numbers their picks.
fn menu_items<'a>(entries: &'a [Entry], ids: &'a [String], next: &mut usize) -> Vec<crate::appkit::MenuItem<'a>> {
    entries.iter().map(|e| {
        if matches!(e.pick, Pick::Separator) && e.submenu.is_empty() {
            return crate::appkit::MenuItem { id: "-", title: "", enabled: false, on: false, submenu: vec![] };
        }
        if e.submenu.is_empty() {
            *next += 1;
            return crate::appkit::MenuItem { id: &ids[*next - 1], title: &e.title, enabled: true, on: e.on, submenu: vec![] };
        }
        crate::appkit::MenuItem { id: "", title: &e.title, enabled: true, on: false, submenu: menu_items(&e.submenu, ids, next) }
    }).collect()
}

/// The menus previewed panes open: the AppKit menus (built lazily, answers through `answers`) and
/// the last one opened, with its pane and its items.
#[derive(Default)]
pub struct Menus {
    dialogs: Option<crate::appkit::Dialogs>,
    open: Option<(String, Vec<Pick>)>,
    built: Vec<Json>,
}

/// The colour panel (made at the first ColorPicker opened, its picks answering through a channel)
/// and the ColorPicker it writes to as (pane, node id), and the share picker last opened with its
/// pane and ShareLink.
#[derive(Default)]
pub struct Panels {
    color: Option<crate::appkit::panels::ColorPanel>,
    color_for: Option<(String, String)>,
    share: crate::appkit::panels::Share,
    share_for: Option<(String, String)>,
}

/// The `<plugin>/<pane>` `leaf` runs: a plugin pane's own, or `agent/view` for an agent pane shown
/// as its view (`agent_view`); None for any other pane.
fn runs_of(leaf: &Leaf, agent_view: bool) -> Option<String> {
    match leaf.kind.as_str() {
        "plugin" if leaf.page.is_none() => Some(leaf.label.clone()),
        "agent" if agent_view => Some("agent/view".to_owned()),
        _ => None,
    }
}

impl Client {
    /// What pane `pane` runs ([`runs_of`]) and the directory of its space, None when it runs no script.
    /// A view's address (`view:<space>/<plugin>/<view>`) runs the view's script while the window shows it.
    fn pane_runs(&self, pane: &str) -> Option<(String, String)> {
        // A window row runs a plugin's pane for the shown space.
        if let Some((space, plugin, entry)) = wheel_proto::parse_row_address(pane) {
            return Some((format!("{plugin}/{entry}"), self.spaces.iter().find(|s| s.id == space).and_then(|s| s.all().next().and_then(|l| s.pane_dir(&l.id))).unwrap_or_default().to_owned()));
        }
        // An agent pane's footer runs a plugin pane in the agent pane's directory (ADR-0035).
        if let Some((agent_pane, plugin, entry)) = wheel_proto::parse_footer_address(pane) {
            let dir = self.spaces.iter().find_map(|s| s.pane_dir(agent_pane)).unwrap_or_default().to_owned();
            return Some((format!("{plugin}/{entry}"), dir));
        }
        if let Some(view) = self.shown_view().filter(|v| v.address == pane) {
            return Some((super::modes::view_mode(view), self.focused_dir().unwrap_or_default()));
        }
        self.spaces.iter().find_map(|s| s.all().find(|l| l.id == pane).map(|l| (s, l))).and_then(|(s, l)| Some((runs_of(l, self.agent_views.contains(pane))?, s.pane_dir(pane).unwrap_or_default().to_owned())))
    }

    /// Runs pane `pane`'s script in this client unless it runs it already: it asks wheeld for the
    /// source and draws the tree in the pane's body. False when `pane` runs no script.
    pub(super) fn host_plugin(&mut self, pane: &str) -> bool {
        let Some(runs) = self.pane_runs(pane) else { return false };
        // A pane that moved to another space keeps its id, and its script's `data.space` is the space it ran in.
        let in_space = self.pane_space(pane).map(|s| s.id.as_str());
        if self.plugins.get(pane).is_some_and(|h| h.runs == runs && h.pane.context.get("space").and_then(Json::as_str) == in_space) {
            return true;
        }
        self.preview_plugin(pane)
    }

    /// The space `pane` lives in: the one a view's address names, else the one whose layout holds it.
    fn pane_space(&self, pane: &str) -> Option<&Space> {
        let space_of = wheel_proto::parse_view_address(pane).map(|(space, _, _)| space).or_else(|| wheel_proto::parse_row_address(pane).map(|(space, _, _)| space));
        // A footer's space is its agent pane's.
        let pane = wheel_proto::parse_footer_address(pane).map_or(pane, |(agent_pane, _, _)| agent_pane);
        self.spaces.iter().find(|s| space_of.map_or_else(|| s.all().any(|l| l.id == pane), |id| s.id == id))
    }

    /// Runs pane `pane`'s script afresh, ending the run it had: a check's clean start. False when
    /// `pane` runs no script.
    pub fn preview_plugin(&mut self, pane: &str) -> bool {
        let Some(runs) = self.pane_runs(pane) else { return false };
        let Some(space) = self.pane_space(pane) else { return false };
        let mut host = PluginHost { runs: runs.clone(), ..Default::default() };
        // The context the script's `view` gets as `data`.
        let mut ids = runs.0.splitn(2, '/');
        let (plugin, plugin_pane) = (ids.next().map(str::to_owned), ids.next().map(str::to_owned));
        let cwd = self.pane_runs(pane).map(|r| r.1).filter(|d| !d.is_empty());
        for (k, v) in [("pane", Some(pane.to_owned())), ("space", Some(space.id.clone())), ("cwd", cwd), ("plugin", plugin), ("plugin_pane", plugin_pane)] {
            host.pane.context.insert(k.into(), v.map_or(Json::Null, Json::String));
        }
        if let Some(old) = self.plugins.insert(pane.to_owned(), host) {
            self.close_plugin(pane, old);
        }
        self.request_plugin_source(pane);
        true
    }

    /// Whether agent pane `pane` draws its `agent/view` page here: the person chose it and the
    /// script runs.
    pub(super) fn agent_view_shown(&self, pane: &str) -> bool {
        self.agent_views.contains(pane) && self.plugins.contains_key(pane)
    }

    /// Plugin pane `leaf`'s script error, shown beside its title; None for any other pane.
    pub(super) fn plugin_error(&self, leaf: &Leaf) -> Option<String> {
        (leaf.kind == "plugin").then(|| self.plugins.get(&leaf.id)?.pane.error().map(str::to_owned)).flatten()
    }

    /// The plugin pane that fills the window's bottom row for the shown space, as a row address:
    /// `strip.artifact` (`<plugin>:<pane>`, default `usage:strip`). None while a `[strip] command`
    /// fills the row in its place.
    pub(super) fn row_address(&self) -> Option<String> {
        let space = self.space_id.as_deref()?;
        if self.strips.contains_key(space) {
            return None;
        }
        let setting = self.strip_artifacts.get(&Some(space.to_owned())).or_else(|| self.strip_artifacts.get(&None));
        let (plugin, entry) = setting.map_or("usage:strip", String::as_str).split_once(':')?;
        Some(wheel_proto::row_address(space, plugin, entry))
    }

    /// The address of the plugin pane that fills the footer under agent pane `agent_pane`: `chat.footer.artifact`
    /// (`<plugin>:<pane>`, default `agent:footer`). None while the pane is in no space or the setting is not `<plugin>:<pane>`.
    pub(super) fn footer_address(&self, agent_pane: &str) -> Option<String> {
        let space = self.spaces.iter().find(|s| s.all().any(|l| l.id == agent_pane))?.id.clone();
        let setting = self.footer_artifacts.get(&Some(space)).or_else(|| self.footer_artifacts.get(&None));
        let (plugin, entry) = setting.map_or("agent:footer", String::as_str).split_once(':')?;
        Some(wheel_proto::footer_address(agent_pane, plugin, entry))
    }

    /// The footer's address under `agent_pane`, its script running.
    pub(super) fn footer_host(&mut self, agent_pane: &str) -> Option<String> {
        let address = self.footer_address(agent_pane)?;
        self.host_plugin(&address).then_some(address)
    }

    /// The texts the footer under agent `agent` drew last, in order; empty while no footer script runs.
    pub fn footer_texts(&self, agent: &str) -> Vec<String> {
        let Some(pane) = self.spaces.iter().find_map(|s| s.shown().find(|l| l.agent.as_deref() == Some(agent)).map(|l| l.id.clone())) else { return vec![] };
        let Some(host) = self.footer_address(&pane).and_then(|a| self.plugins.get(&a)) else { return vec![] };
        host.pane.component_texts().into_iter().filter(|c| c.get("type").is_some_and(|t| t == "Text")).filter_map(|mut c| c.remove("text")).collect()
    }

    /// Ends the footer scripts whose agent pane is no longer drawn, `live` being the agent panes drawn this frame.
    pub(super) fn end_footer_hosts(&mut self, live: &std::collections::HashSet<String>) {
        let stale: Vec<String> = self.plugins.keys().filter(|k| wheel_proto::parse_footer_address(k).is_some_and(|(pane, _, _)| !live.contains(pane))).cloned().collect();
        for address in stale {
            self.end_plugin(&address);
        }
    }

    /// Each frame: the row's script runs and a row no longer shown ends its own. Returns the
    /// address of the row drawn.
    pub(super) fn sync_row_host(&mut self) -> Option<String> {
        let wanted = self.row_address();
        let stale: Vec<String> = self.plugins.keys().filter(|k| k.starts_with("row:") && Some(*k) != wanted.as_ref()).cloned().collect();
        for address in stale {
            self.end_plugin(&address);
        }
        wanted.filter(|a| self.host_plugin(a))
    }

    /// Page `pane`'s cached body `size` big. When GPUI replays it, the embeds its last draw
    /// painted are painted again, though no paint of theirs runs.
    pub(super) fn page_view(&mut self, pane: &str, size: (f32, f32), cx: &mut Context<Self>) -> gpui::AnyElement {
        if let Some(host) = self.plugins.get(pane) {
            let last = Some(self.frames.saturating_sub(1));
            for e in host.native.embeds.values().filter(|e| e.drawn.get() == last) {
                e.drawn.set(Some(self.frames));
            }
            for o in host.overlays.values().filter(|o| o.drawn.get() == last) {
                o.drawn.set(Some(self.frames));
            }
        }
        timing::timed(pane.into(), None, self.bodies.page(pane, size, cx))
    }

    /// Page `pane` drawn `w` by `h` for its cached body: an embed counts as painted only when
    /// this draw paints it, and what the draw itself changed in the host is drawn.
    pub(super) fn draw_page(&mut self, pane: &str, w: f32, h: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        if let Some(host) = self.plugins.get(pane) {
            for e in host.native.embeds.values() {
                e.drawn.set(None);
            }
            for o in host.overlays.values() {
                o.drawn.set(None);
            }
        }
        self.bodies.drawing(pane);
        let body = self.plugin_body(pane, w, h, window, cx);
        self.bodies.drew();
        self.plugins.drew(pane);
        // A Button's copy checkmark shows for 1.5 s: the page draws again when the last one ends.
        let shown = std::time::Duration::from_millis(1500);
        if let Some(left) = self.plugins.get(pane).and_then(|h| h.copied.values().filter_map(|at| shown.checked_sub(at.elapsed())).max()) {
            let pane = pane.to_owned();
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(left).await;
                this.update(cx, |c, cx| {
                    c.plugins.mark(&pane);
                    cx.notify();
                }).ok();
            }).detach();
        }
        body
    }

    /// Pane `pane`'s page `w` by `h`, with `body` recording where it lies (the check's pictures and `pane shot`).
    pub(super) fn plugin_body(&mut self, pane: &str, w: f32, h: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let el = self.plugin_element(pane, w, h, window, cx);
        div().relative().flex_none().w(px(w)).h(px(h)).overflow_hidden().children(el).child(recorded(pane, "body", &self.controls))
    }

    /// Ends pane `pane`'s script: its feeds are dropped with wheeld.
    pub fn end_plugin(&mut self, pane: &str) {
        if let Some(host) = self.plugins.remove(pane) {
            self.close_plugin(pane, host);
        }
    }

    /// Ends `host`'s script and drops its feeds with wheeld: `close` puts their unsubscribes in
    /// its outbox, which nothing else drains once the host is gone.
    fn close_plugin(&self, pane: &str, mut host: PluginHost) {
        host.pane.close();
        for effect in host.pane.take_effects() {
            if let Effect::Feeds { unsubscribe, .. } = effect {
                for (feed, params) in unsubscribe {
                    self.release_feed(pane, feed, params);
                }
            }
        }
    }

    /// Ends wheeld's forward of `feed` with `params` for `pane` once nothing here reads it. The
    /// pane's script and its view's badge share one forward, which wheeld keys by pane, feed and
    /// params, so whichever lets go first leaves it to the other.
    pub(super) fn release_feed(&self, pane: &str, feed: String, params: Json) {
        if feed == local_store::FEED || feed == SERVERS_FEED {
            return;
        }
        if feed == REMOTE {
            if let Some(server) = params.get("server").and_then(Json::as_str) {
                crate::directory::relay_release(server, &self.reader(pane), &params);
            }
            return;
        }
        let script_reads = self.plugins.get(pane).is_some_and(|h| h.pane.feeds().iter().any(|(f, p)| *f == feed && same_params(p, &params)));
        if script_reads || self.reads_badge(pane, &feed, &params) {
            return;
        }
        self.send(&ClientMsg::FeedUnsubscribe { req: None, pane: pane.into(), feed, params });
    }

    fn request_plugin_source(&mut self, pane: &str) {
        if self.link != Link::Up {
            if let Some(host) = self.plugins.get_mut(pane) {
                host.pane.fail_message("no connection to wheeld");
            }
            return;
        }
        let req = self.req();
        if let Some(host) = self.plugins.get_mut(pane) {
            host.source_req = Some(req);
        }
        self.send(&ClientMsg::PluginSource { req: Some(req), pane: pane.into() });
    }

    /// Where pane `pane`'s device-local values are kept: this server, its plugin and its id.
    fn local_owner(&self, pane: &str) -> Option<local_store::Owner> {
        let plugin = self.plugins.get(pane)?.runs.0.split('/').next()?.to_owned();
        Some(local_store::Owner { server: self.server().to_owned(), plugin, pane: pane.to_owned() })
    }

    /// Gives the script the value of its `wheel.local` feed `{key}`, from this device: `{key, value}`, or null when none is saved.
    fn serve_local_feed(&mut self, pane: &str, feed: &str, params: &Json) {
        let Some(owner) = self.local_owner(pane) else { return };
        let key = params.get("key").and_then(Json::as_str).unwrap_or_default();
        let value = local_store::with(|s| s.get(&owner, key)).map(|v| serde_json::json!({"key": key, "value": v}));
        if let Some(host) = self.plugins.get_mut(pane) {
            host.pane.feed_update(feed, params, Some(&value.unwrap_or(Json::Null)), None, false);
        }
    }

    /// `wheel.local.put {key, value}` and `wheel.local.delete {key}`: saves or removes the value here, answers the
    /// script like wheeld's store does (`{key}`, and `{key, deleted}` for a delete), and gives each of the pane's
    /// readers of that key its new value.
    fn run_local_action(&mut self, pane: &str, name: &str, args: &Json) {
        let Some(owner) = self.local_owner(pane) else { return };
        let Some(key) = args.get("key").and_then(Json::as_str).map(str::to_owned) else {
            if let Some(host) = self.plugins.get_mut(pane) {
                host.pane.action_failed(name, &format!("{name} needs a text `key`"));
            }
            return;
        };
        let result = if name == local_store::PUT {
            local_store::with(|s| s.put(&owner, &key, args.get("value").cloned().unwrap_or(Json::Null)));
            serde_json::json!({"key": key})
        } else {
            let deleted = local_store::with(|s| s.delete(&owner, &key));
            serde_json::json!({"key": key, "deleted": deleted})
        };
        let readers: Vec<Json> = self.plugins.get(pane).map(|h| {
            h.pane.feeds().into_iter().filter(|(f, p)| f == local_store::FEED && p.get("key").and_then(Json::as_str) == Some(&key)).map(|(_, p)| p).collect()
        }).unwrap_or_default();
        for params in readers {
            self.serve_local_feed(pane, local_store::FEED, &params);
        }
        if let Some(host) = self.plugins.get_mut(pane) {
            host.pane.action_result(name, result);
        }
    }

    /// Who pane `pane` is to the directory, which reads other servers for it.
    fn reader(&self, pane: &str) -> crate::directory::Reader {
        crate::directory::Reader { window: self.window_id.clone(), home: self.server().to_owned(), pane: pane.to_owned() }
    }

    /// The plugin address of pane `pane`'s own package and entry, which another server checks.
    fn plugin_address(&self, pane: &str) -> Option<String> {
        let (plugin, entry) = self.plugins.get(pane)?.runs.0.split_once('/')?;
        Some(wheel_proto::plugin_address(plugin, entry))
    }

    /// `wheel.remote {server, feed, params}`: the directory reads `feed` on that server for the pane.
    fn remote_subscribe(&mut self, pane: &str, asked: Json) {
        let server = asked.get("server").and_then(Json::as_str).unwrap_or_default().to_owned();
        let feed = asked.get("feed").and_then(Json::as_str).unwrap_or_default().to_owned();
        let params = asked.get("params").cloned().unwrap_or(Json::Null);
        let started = if server.is_empty() || feed.is_empty() {
            Err(format!("{REMOTE} needs params {{server, feed, params}}"))
        } else if server == self.server() {
            Err(format!("{server} is this pane's own server: read {feed} directly"))
        } else {
            match self.plugin_address(pane) {
                Some(address) => crate::directory::relay_subscribe(&server, self.reader(pane), address, feed, params, asked.clone()),
                None => Err("this pane runs no plugin".to_owned()),
            }
        };
        if let Err(message) = started {
            self.log(format!("plugin {pane}: {REMOTE} {asked} refused: {message}"));
            if let Some(host) = self.plugins.get_mut(pane) {
                host.pane.feed_failed(REMOTE, &asked, &message);
            }
        }
    }

    /// `wheel.show {pane, server?}`: this window shows `pane` of `server` (a `wheel.servers` key; the pane's own
    /// server when absent). The script gets `{pane, server}`, or why it could not.
    fn show_action(&mut self, pane: &str, args: &Json) {
        let target = args.get("pane").and_then(Json::as_str).unwrap_or_default().to_owned();
        let server = args.get("server").and_then(Json::as_str).filter(|s| !s.is_empty()).unwrap_or(self.server()).to_owned();
        let shown = if target.is_empty() {
            Err(format!("{SHOW} needs args {{pane, server?}}"))
        } else if self.solo.is_some() {
            Err("a pane drawn alone for a shot shows nothing".to_owned())
        } else {
            crate::directory::show_pane_of(&self.window_id, &server, &target)
        };
        self.log(format!("plugin {pane}: {SHOW} {target} on {server}: {}", shown.as_ref().map_or_else(|m| m.as_str(), |()| "asked")));
        let Some(host) = self.plugins.get_mut(pane) else { return };
        match shown {
            Ok(()) => host.pane.action_result(SHOW, serde_json::json!({"pane": target, "server": server})),
            Err(message) => host.pane.action_failed(SHOW, &message),
        }
    }

    /// `wheel.remote {server, action, args}`: the directory invokes `action` on that server for the pane.
    fn remote_action(&mut self, pane: &str, args: &Json) {
        let server = args.get("server").and_then(Json::as_str).unwrap_or_default();
        let action = args.get("action").and_then(Json::as_str).unwrap_or_default();
        let sent = if server.is_empty() || action.is_empty() {
            Err(format!("{REMOTE} needs args {{server, action, args}}"))
        } else if server == self.server() {
            Err(format!("{server} is this pane's own server: invoke {action} directly"))
        } else {
            match self.plugin_address(pane) {
                Some(address) => crate::directory::relay_action(server, self.reader(pane), address, action.to_owned(), args.get("args").cloned().unwrap_or(Json::Null)),
                None => Err("this pane runs no plugin".to_owned()),
            }
        };
        if let Err(message) = sent {
            self.log(format!("plugin {pane}: {REMOTE} action {action} on {server} refused: {message}"));
            if let Some(host) = self.plugins.get_mut(pane) {
                host.pane.action_failed(REMOTE, &message);
            }
        }
    }

    /// A value or change of a feed the pane reads on another server.
    pub fn on_remote_feed(&mut self, pane: &str, asked: &Json, value: Option<&Json>, patch: Option<&Json>, stale: bool) {
        let Some(host) = self.plugins.get_mut(pane).filter(|h| h.pane.feeds().iter().any(|(f, p)| f == REMOTE && same_params(p, asked))) else { return };
        host.pane.feed_update(REMOTE, asked, value, patch, stale);
        self.drain_plugin(pane);
    }

    /// The other server refused a feed the pane reads there.
    pub fn on_remote_feed_failed(&mut self, pane: &str, asked: &Json, message: &str) {
        self.log(format!("plugin {pane}: {REMOTE} {asked} failed: {message}"));
        let Some(host) = self.plugins.get_mut(pane) else { return };
        host.pane.feed_failed(REMOTE, asked, message);
        self.drain_plugin(pane);
    }

    /// The answer to an action the pane invoked on another server.
    pub fn on_remote_action(&mut self, pane: &str, result: Result<Json, String>) {
        let Some(host) = self.plugins.get_mut(pane) else { return };
        match result {
            Ok(result) => host.pane.action_result(REMOTE, result),
            Err(message) => host.pane.action_failed(REMOTE, &message),
        }
        self.drain_plugin(pane);
    }

    /// Give each pane here that reads `wheel.servers` the app's list, when it changed since the
    /// last time; whether it did.
    pub fn serve_servers(&mut self) -> bool {
        let readers: Vec<(String, Json)> = self.plugins.iter()
            .flat_map(|(pane, h)| h.pane.feeds().into_iter().filter(|(f, _)| f == SERVERS_FEED).map(move |(_, p)| (pane.clone(), p)))
            .collect();
        if readers.is_empty() {
            return false;
        }
        let value = crate::directory::servers_value(self.server());
        if self.servers_served.as_ref() == Some(&value) {
            return false;
        }
        self.servers_served = Some(value.clone());
        for (pane, params) in readers {
            if let Some(host) = self.plugins.get_mut(&pane) {
                host.pane.feed_update(SERVERS_FEED, &params, Some(&value), None, false);
            }
            self.drain_plugin(&pane);
        }
        true
    }

    /// Sends what pane `pane`'s script asked for since the last call: its feed changes, its actions
    /// and the text its buttons copy.
    pub(super) fn drain_plugin(&mut self, pane: &str) {
        loop {
            let Some(effects) = self.plugins.get_mut(pane).map(|h| h.pane.take_effects()) else { return };
            if effects.is_empty() {
                return;
            }
            for effect in effects {
                match effect {
                    Effect::Feeds { subscribe, unsubscribe } => {
                        for (feed, params) in unsubscribe {
                            self.release_feed(pane, feed, params);
                        }
                        for (feed, params) in subscribe {
                            if feed == local_store::FEED {
                                self.serve_local_feed(pane, &feed, &params);
                                continue;
                            }
                            if feed == SERVERS_FEED {
                                let value = crate::directory::servers_value(self.server());
                                if let Some(host) = self.plugins.get_mut(pane) {
                                    host.pane.feed_update(&feed, &params, Some(&value), None, false);
                                }
                                // Every reader here holds this value now, so a change from it is told to all of them.
                                self.serve_servers();
                                continue;
                            }
                            if feed == REMOTE {
                                self.remote_subscribe(pane, params);
                                continue;
                            }
                            // With no connection nothing is sent: the reconnect subscribes every feed the pane holds.
                            if self.link != Link::Up {
                                continue;
                            }
                            let req = self.req();
                            self.plugins.get_mut(pane).unwrap().feed_reqs.insert(req, (feed.clone(), params.clone()));
                            self.send(&ClientMsg::FeedSubscribe { req: Some(req), pane: pane.into(), feed, params });
                        }
                    }
                    Effect::Action { name, args } if name == local_store::PUT || name == local_store::DELETE => {
                        self.run_local_action(pane, &name, &args);
                    }
                    Effect::Action { name, args } if name == REMOTE => self.remote_action(pane, &args),
                    Effect::Action { name, args } if name == SHOW => self.show_action(pane, &args),
                    Effect::Action { name, args } => {
                        if self.link == Link::Up {
                            let req = self.req();
                            self.plugins.get_mut(pane).unwrap().action_reqs.insert(req, name.clone());
                            self.send(&ClientMsg::PluginAction { req: Some(req), pane: pane.into(), action: name, args });
                        } else {
                            // Never from inside the script's own `update` or `view`: the loop above returned from it.
                            self.plugins.get_mut(pane).unwrap().pane.action_failed(&name, "no connection to wheeld");
                        }
                    }
                    Effect::Copy(text) => self.plugin_copied.push(Copied::Text(text)),
                    Effect::CopyImage(url) => self.plugin_copied.push(Copied::Image(url)),
                    Effect::Reveal(url) => self.plugin_revealed.push(url),
                }
            }
        }
    }

    /// A `plugin_source`, `feed_update`, `plugin_action` or `error` for a previewed plugin pane.
    /// Returns whether it was one; a `feed_update` for any other pane is left for the queue and
    /// the rest.
    pub fn on_plugin_message(&mut self, message: &ServerMsg) -> bool {
        if self.on_embed_message(message) {
            return true;
        }
        // A view's badge reads the same feed as its script may: both take the update.
        let badge = self.on_badge_update(message);
        let pane = match message {
            ServerMsg::PluginSource { req, pane, chunk, source, modules, .. } => {
                let Some(host) = self.plugins.get_mut(pane) else { return false };
                if req.is_some() && *req == host.source_req {
                    host.source_req = None;
                }
                host.pane.load(source, modules.clone().into_iter().collect(), chunk);
                pane.clone()
            }
            ServerMsg::FeedUpdate { req, pane, feed, params, value, patch, stale } => {
                // Only a feed the script reads: the same pane may carry another reader's feed (the queue's).
                let Some(host) = self.plugins.get_mut(pane).filter(|h| {
                    req.is_some_and(|r| h.feed_reqs.contains_key(&r)) || h.pane.feeds().iter().any(|(f, p)| f == feed && same_params(p, params))
                }) else { return badge };
                if let Some(req) = req {
                    host.feed_reqs.remove(req);
                }
                host.pane.feed_update(feed, params, value.as_ref(), patch.as_ref(), *stale);
                pane.clone()
            }
            ServerMsg::PluginAction { req, pane, result, .. } => {
                let Some(host) = self.plugins.get_mut(pane) else { return false };
                let Some(action) = host.action_reqs.remove(req) else { return false };
                host.pane.action_result(&action, result.clone());
                pane.clone()
            }
            ServerMsg::Error { req: Some(req), message, .. } => {
                let quiet = self.server_restart().blocks();
                let Some((pane, host)) = self.plugins.iter_mut().find(|(_, h)| h.source_req == Some(*req) || h.feed_reqs.contains_key(req) || h.action_reqs.contains_key(req)) else { return false };
                if let Some(action) = host.action_reqs.remove(req) {
                    // An empty message gives the script its turn back (a draft restored) with nothing to show.
                    host.pane.action_failed(&action, if quiet { "" } else { message });
                } else if let Some((feed, params)) = host.feed_reqs.remove(req) {
                    // A footer whose agent is not there yet (`no agent <id>`): the server said it was stopping, so wait for the agent
                    // and subscribe again on the next render, showing nothing.
                    if quiet {
                        host.pane.feed_dropped(&feed, &params);
                    } else {
                        host.pane.feed_failed(&feed, &params, message);
                    }
                } else {
                    host.source_req = None;
                    if !quiet {
                        host.pane.fail_message(message);
                    }
                }
                pane.clone()
            }
            _ => return false,
        };
        self.drain_plugin(&pane);
        true
    }

    /// Puts what previewed panes' Buttons copied on the pasteboard, the last copy winning. A picture
    /// goes once wheeld has sent its bytes: until then it stays the last copy, asked again each frame.
    pub(super) fn flush_plugin_copies(&mut self, cx: &mut App) {
        let last = self.plugin_copied.pop();
        self.plugin_copied.clear();
        match last {
            Some(Copied::Text(text)) => cx.write_to_clipboard(gpui::ClipboardItem::new_string(text)),
            Some(Copied::Image(url)) => {
                let Some((server, path)) = wheel_plugin_view::draw::page_file(&url) else {
                    self.log(format!("plugin copy image {url}: not a file url"));
                    return;
                };
                match self.images.page_on(&server, &path) {
                    super::images::Load::Loaded { image, bytes, .. } => {
                        self.log(format!("plugin copy image {path}: {bytes} bytes"));
                        cx.write_to_clipboard(gpui::ClipboardItem { entries: vec![gpui::ClipboardEntry::Image((*image).clone())] });
                    }
                    super::images::Load::Failed { error, .. } => self.log(format!("plugin copy image {path}: {error}")),
                    super::images::Load::Waiting => self.plugin_copied.push(Copied::Image(url)),
                }
            }
            None => {}
        }
    }

    /// A plugin's `{reveal = {url}}`: show that file in Finder, a remote one's copy.
    pub(super) fn reveal_plugin_file(&mut self, url: &str, cx: &mut Context<Self>) {
        let Some((server, path)) = wheel_plugin_view::draw::page_file(url) else {
            return self.log(format!("plugin reveal {url}: not a file url"));
        };
        if !server.is_empty() && server != self.server() {
            return self.log(format!("plugin reveal {url}: a file on a server this window is not on"));
        }
        let mut record = serde_json::json!({"file": path});
        self.open_wheeld_file(super::open_file::FileAt::Path(path), super::open_file::How::Reveal, &mut record, cx);
        self.log(format!("plugin reveal: {record}"));
    }

    /// `pane_reload` for a previewed pane: its script runs from the top with the source read again.
    pub fn reload_plugin(&mut self, pane: &str) -> bool {
        let Some(host) = self.plugins.get_mut(pane) else { return false };
        host.pane.restart();
        self.request_plugin_source(pane);
        true
    }

    /// The connection came up again: wheeld forgot every request and subscription with the old one,
    /// so each previewed pane asks for its script again, keeping its state, and subscribes again.
    pub(super) fn plugin_link_up(&mut self) {
        // wheeld forgot the badges' subscriptions too: the next frame subscribes them again.
        self.view_badges.clear();
        let panes: Vec<String> = self.plugins.keys().cloned().collect();
        for pane in panes {
            self.request_plugin_source(&pane);
            let feeds = self.plugins[&pane].pane.feeds();
            for (feed, params) in feeds.into_iter().filter(|(f, _)| f != local_store::FEED && f != SERVERS_FEED && f != REMOTE) {
                let req = self.req();
                self.plugins.get_mut(&pane).unwrap().feed_reqs.insert(req, (feed.clone(), params.clone()));
                self.send(&ClientMsg::FeedSubscribe { req: Some(req), pane: pane.clone(), feed, params });
            }
        }
    }

    /// The connection dropped: answers to what was asked on it never come.
    pub(super) fn plugin_link_down(&mut self, reason: &str) {
        // A wheeld that said it is stopping is expected back: its agent panes' footers say nothing until then.
        let quiet = self.server_restart().blocks();
        for host in self.plugins.values_mut() {
            host.source_req = None;
            host.feed_reqs.clear();
            for action in std::mem::take(&mut host.action_reqs).into_values() {
                host.pane.action_failed(&action, if quiet { "" } else { "lost the connection to wheeld" });
            }
            if !quiet {
                host.pane.fail_message(&format!("lost the connection to wheeld ({reason}), retrying"));
            }
        }
    }

    /// The scripts of panes that run none any more end: a pane gone, of another kind, or an agent
    /// pane back on its native view.
    pub(super) fn prune_plugins(&mut self) {
        let gone: Vec<String> = self.plugins.keys().filter(|p| self.pane_runs(p).is_none()).cloned().collect();
        for pane in gone {
            // A pane no space holds any more is closed: its device-local values go with it.
            if self.link == Link::Up && !self.spaces.is_empty() && self.pane_space(&pane).is_none() {
                if let Some(owner) = self.local_owner(&pane) {
                    local_store::with(|s| s.forget(&owner));
                }
            }
            self.end_plugin(&pane);
        }
    }

    // MARK: what the person (or a check) does

    /// The TextField of the pane that has the keyboard whose input the pane gives the keyboard to, if one.
    pub fn plugin_field_input(&self) -> Option<gpui::Entity<gpui_component::input::InputState>> {
        let host = self.plugins.get(self.focus.current.as_deref()?)?;
        let id = host.focused_embed.as_deref()?;
        host.pane.tree.node(id).filter(|n| n.component == "TextField")?;
        // Only the copy a ViewThatFits draws takes the window's keyboard.
        if !fits_shows(&host.pane.tree, &host.fits.borrow(), id) {
            return None;
        }
        host.fields.get(id).map(|(_, input, _)| input.clone())
    }

    /// The id of the plugin TextField, in pane `pane`, whose input holds the window's keyboard: for a check.
    pub fn plugin_field_focused(&self, pane: &str, window: &gpui::Window, cx: &gpui::App) -> Option<String> {
        let host = self.plugins.get(pane)?;
        host.fields.iter().find(|(_, (_, input, _))| gpui::Focusable::focus_handle(input.read(cx), cx).is_focused(window)).map(|(id, _)| id.clone())
    }

    /// A key while Table `id` holds the keyboard, as SwiftUI's Table takes it: Escape clears a
    /// selection the page owns, Return opens its first selected row as a double click does.
    pub(super) fn plugin_open_menu(&mut self, pane: &str, items: Vec<Entry>, cx: &mut Context<Self>) {
        if self.plugin_menu.dialogs.is_none() {
            let (tx, mut rx) = futures::channel::mpsc::unbounded();
            self.plugin_menu.dialogs = Some(crate::appkit::Dialogs::new(self.hidden, tx));
            cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                while let Some(answer) = rx.next().await {
                    if let crate::appkit::Answer::Menu(item) = answer && this.update(cx, |c, cx| { c.plugin_menu_chosen(&item, cx); cx.notify(); }).is_err() {
                        break;
                    }
                }
            }).detach();
        }
        let mut picks = vec![];
        wheel_plugin_view::host::flatten(&items, &mut picks);
        let ids: Vec<String> = (0..picks.len()).map(|i| i.to_string()).collect();
        let entries = menu_items(&items, &ids, &mut 0);
        self.plugin_menu.built = self.plugin_menu.dialogs.as_mut().unwrap().context_menu(&entries);
        self.plugin_menu.open = Some((pane.to_owned(), picks));
    }

    /// Item `item` (its index) of the open menu was picked.
    pub(super) fn plugin_menu_chosen(&mut self, item: &str, cx: &mut App) {
        let Some((pane, items)) = self.plugin_menu.open.take() else { return };
        if let Some(pick) = item.parse::<usize>().ok().and_then(|i| items.into_iter().nth(i)) {
            self.plugin_pick(&pane, pick, cx);
        }
    }

    /// A click on ColorPicker `id`'s well: the colour panel shows the node's colour (opacity per
    /// `supportsOpacity`, default true) and writes each colour picked to the node, until a later well takes it.
    pub fn plugin_color_open(&mut self, pane: &str, id: &str, cx: &mut Context<Self>) {
        let Some(n) = self.plugins.get(pane).and_then(|h| h.pane.tree.node(id)) else { return };
        let hex = n.value().and_then(Json::as_str).filter(|v| crate::appkit::panels::hex_rgb(v).is_some()).map(str::to_owned)
            .unwrap_or_else(|| format!("#{:06X}", wheel_plugin_view::draw::ACCENT));
        let alpha = n.bool("supportsOpacity").unwrap_or(true);
        if self.plugin_panels.color.is_none() {
            let (tx, mut rx) = futures::channel::mpsc::unbounded();
            self.plugin_panels.color = Some(crate::appkit::panels::ColorPanel::new(self.hidden, tx));
            cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                while let Some(hex) = rx.next().await {
                    if this.update(cx, |c, cx| { c.plugin_color_picked(hex, cx); cx.notify(); }).is_err() {
                        break;
                    }
                }
            }).detach();
        }
        self.plugin_panels.color.as_ref().unwrap().open(&hex, alpha);
        self.plugin_panels.color_for = Some((pane.to_owned(), id.to_owned()));
    }

    /// The colour panel sent `hex`: the ColorPicker it serves takes it as its value.
    fn plugin_color_picked(&mut self, hex: String, cx: &mut App) {
        if let Some((pane, id)) = self.plugin_panels.color_for.clone() {
            self.plugin_set(&pane, &id, Json::String(hex), cx);
        }
    }

    /// A `fileImporter` presented on node `id`: the Mac's open panel (files only). When wheeld runs on another machine each pick is
    /// uploaded to it, so the `paths` the script gets are paths there; on this machine they are the picks. Cancelling raises `paths = {}`,
    /// and an upload that failed raises the paths that made it with `error`.
    pub fn plugin_pick_files(&mut self, pane: &str, id: &str, key: &str, multiple: bool, types: Vec<String>, cx: &mut Context<Self>) {
        self.log(format!("plugin file importer pane={pane} node={id} multiple={multiple} types={}", types.join(",")));
        let chosen = crate::appkit::dialogs::pick_files(multiple, &types);
        let (pane, id, key) = (pane.to_owned(), id.to_owned(), key.to_owned());
        let endpoint = self.endpoint.clone();
        cx.spawn(async move |this, cx| {
            // A cancelled panel closes the channel: no files.
            let picked: Vec<std::path::PathBuf> = chosen.await.unwrap_or_default().into_iter().map(Into::into).collect();
            let (stored, error) = stored_paths(&endpoint, &pane, picked).await;
            let _ = this.update(cx, |this, cx| {
                this.plugin_raise_files(&pane, &id, &key, stored, error, serde_json::json!({}), cx);
            });
        })
        .detach();
    }

    /// Raises `key` on node `id` with `paths` (and `error` when a file did not arrive), `extra` fields added.
    #[allow(clippy::too_many_arguments)]
    fn plugin_raise_files(&mut self, pane: &str, id: &str, key: &str, paths: Vec<String>, error: Option<String>, mut context: Json, cx: &mut Context<Self>) {
        if let Some(why) = &error {
            self.log(format!("plugin files pane={pane} node={id}: {why}"));
        }
        context["paths"] = serde_json::json!(paths);
        if let Some(why) = error {
            context["error"] = Json::String(why);
        }
        self.plugin_raise(pane, id, key, &context, cx);
        cx.notify();
    }

    /// A drag of files entered or left a `dropDestination`: its `isTargeted` action, if it names one, gets `targeted`.
    pub(super) fn plugin_drop_targeted(&mut self, key: &str, targeted: bool, cx: &mut Context<Self>) {
        let Some((pane, id, i)) = parse_drop_key(key) else { return };
        self.plugin_raise(&pane, &id, &format!("modifiers.{i}.dropDestination.isTargeted"), &serde_json::json!({"targeted": targeted}), cx);
    }

    /// Files dropped on a `dropDestination`: sent to wheeld's machine as a file importer's picks are, then its `action` gets
    /// `paths` and the drop's `x` and `y` in the node's points.
    pub(super) fn plugin_dropped(&mut self, key: &str, paths: &[std::path::PathBuf], at: (f32, f32), cx: &mut Context<Self>) {
        let Some((pane, id, i)) = parse_drop_key(key) else { return };
        self.plugin_drop_targeted(key, false, cx);
        self.log(format!("plugin file drop pane={pane} node={id} files={}", paths.len()));
        let (endpoint, picked, action) = (self.endpoint.clone(), paths.to_vec(), format!("modifiers.{i}.dropDestination.action"));
        cx.spawn(async move |this, cx| {
            let (stored, error) = stored_paths(&endpoint, &pane, picked).await;
            let _ = this.update(cx, |this, cx| {
                this.plugin_raise_files(&pane, &id, &action, stored, error, serde_json::json!({"x": at.0, "y": at.1}), cx);
            });
        })
        .detach();
    }

    /// A press on ShareLink `id`: the share picker opens under where the link was drawn, with its
    /// `item`. SwiftUI's ShareLink drops `subject` and `message` on the Mac, so they go nowhere here either.
    pub fn plugin_share(&mut self, pane: &str, id: &str) {
        let Some(n) = self.plugins.get(pane).and_then(|h| h.pane.tree.node(id)) else { return };
        let item = n.string("item").unwrap_or("").to_owned();
        let at = self.control_bounds(pane, id).map_or([0.; 4], |(x, y, w, h)| [x, y, w, h].map(f64::from));
        self.plugin_panels.share.open(self.native.ns_view(), at, &item, self.hidden);
        self.plugin_panels.share_for = Some((pane.to_owned(), id.to_owned()));
    }

    /// Draws previewed pane `pane` at `width` instead of the pane's own, for a check; None goes back.
    pub fn plugin_preview_width(&mut self, pane: &str, width: Option<f32>, cx: &mut Context<Self>) -> bool {
        // `get_mut` marks the page and the notify draws it at the new width.
        let Some(host) = self.plugins.get_mut(pane) else { return false };
        host.width = width;
        cx.notify();
        true
    }

    /// Scrolls previewed pane `pane`'s page so `y` points of it lie above the top.
    pub fn plugin_preview_scroll(&mut self, pane: &str, y: f32, cx: &mut Context<Self>) -> bool {
        // `get_mut` marks the page and the notify draws it: a scroll moves what its cached view shows.
        let Some(host) = self.plugins.get_mut(pane) else { return false };
        host.scroll.set_offset(gpui::point(px(0.), px(-y)));
        cx.notify();
        true
    }

    /// The `plugin` op on plugin pane `pane` (the debug server's `/plugin`, the check): `args.action`
    /// is `state`, `press`, `hover`, `set`, `raise`, `scroll`, `agent_send`, `stream_key` or
    /// `stream_click`, with `component`, `value`, `key`, `context`, `to` and `dy`, or `color_panel`, whose
    /// `value` (`#RRGGBB`) is set on the colour panel serving one of the pane's ColorPickers, as a
    /// person's pick sets it. The reply is `ok`
    /// and the pane's state ([`Client::plugin_state`]), or `ok` false and a `message` when no plugin
    /// pane `pane` runs here.
    pub fn plugin_op(&mut self, pane: &str, args: &Json, cx: &mut Context<Self>) -> Json {
        if !self.plugins.contains_key(pane) {
            return serde_json::json!({"ok": false, "message": "no plugin pane"});
        }
        let text = |k: &str| args.get(k).and_then(Json::as_str).map(str::to_owned);
        let (component, value) = (text("component"), text("value"));
        let ok = match args.get("action").and_then(Json::as_str).unwrap_or("") {
            "press" => component.is_some_and(|c| self.plugin_press(pane, &c, cx)),
            "hover" => self.plugins.get_mut(pane).is_some_and(|h| h.pane.hover(component.as_deref())),
            "set" => match (component, args.get("value")) {
                (Some(c), Some(v)) => self.plugin_set(pane, &c, v.clone(), cx),
                _ => false,
            },
            "menu" => component.is_some_and(|c| {
                let at = self.plugins.get(pane).and_then(|h| h.pane.tree.node(&c)).and_then(|n| n.modifiers().position(|m| m.contains_key("contextMenu")));
                at.is_some_and(|i| self.plugin_context_menu(pane, &c, i, cx))
            }),
            "menu_pick" => value.is_some_and(|v| {
                let open = self.plugin_menu.open.as_ref().is_some_and(|(p, _)| p == pane);
                if open {
                    self.plugin_menu_chosen(&v, cx);
                }
                open
            }),
            "raise" => match (component, text("key")) {
                (Some(c), Some(k)) => self.plugin_raise(pane, &c, &k, args.get("context").unwrap_or(&Json::Null), cx),
                _ => false,
            },
            // `get_mut` marks the page: a scroll moves what its cached view shows.
            "scroll" => ScrollTo::from_args(args).is_some_and(|to| self.plugins.get_mut(pane).is_some_and(|h| h.scroll_to(to))),
            "agent_send" => match (component, value) {
                (Some(c), Some(v)) => self.plugin_agent_send(pane, &c, &v),
                _ => false,
            },
            "stream_key" => match (component, value) {
                (Some(c), Some(v)) => self.plugin_stream_touch(pane, &c, &wheel_gpui_core::native::StreamTouch::Type(v)),
                _ => false,
            },
            "stream_click" => component.is_some_and(|c| self.plugin_stream_touch(pane, &c, &wheel_gpui_core::native::StreamTouch::Click)),
            "color_panel" => value.is_some_and(|v| self.plugin_panels.color_for.as_ref().is_some_and(|(p, _)| p == pane) && self.plugin_panels.color.as_ref().is_some_and(|c| c.pick(&v))),
            _ => true,
        };
        cx.notify();
        let mut reply = self.plugin_state(pane);
        reply["ok"] = ok.into();
        // `text`: where the drawn text holding `value` lies, for a check's drag.
        if args.get("action").and_then(Json::as_str) == Some("text") {
            let found = self.plugins.get(pane).and_then(|h| h.select.bounds_of(args.get("value").and_then(Json::as_str).unwrap_or("")));
            reply["text"] = found.map_or(Json::Null, |b| serde_json::json!({"x": f32::from(b.origin.x), "y": f32::from(b.origin.y), "w": f32::from(b.size.width), "h": f32::from(b.size.height)}));
        }
        reply["menu"] = serde_json::json!(self.plugin_menu.open.as_ref().filter(|(p, _)| p == pane).map(|_| &self.plugin_menu.built));
        reply
    }

    /// Answers the plugin-pane asks of `wheel pane observe|click|type|set|scroll` the last event queued.
    pub(crate) fn run_plugin_inspects(&mut self, cx: &mut Context<Self>) {
        for (id, pane, op, arg) in std::mem::take(&mut self.plugin_inspects) {
            match self.inspect_plugin(&pane, &op, arg.as_deref(), cx) {
                Ok(text) => self.send(&ClientMsg::Inspected { id, text }),
                Err(message) => self.send(&ClientMsg::RenderRefused { id, message }),
            }
        }
    }

    /// `op` on plugin pane `pane` with `arg` (a JSON request, as for a browser pane), from the pane's own view tree:
    /// `observe` lists its controls, `click`, `set` and `type` act on one as a person's press or edit does, and `scroll`
    /// moves the pane. Err is `<code>: <why>`, the code one of `wheel_luau::drive::Refusal`'s.
    fn inspect_plugin(&mut self, pane: &str, op: &str, arg: Option<&str>, cx: &mut Context<Self>) -> Result<String, String> {
        let args: Json = match arg {
            Some(text) if !text.is_empty() => serde_json::from_str(text).map_err(|e| format!("bad_value: the request is not JSON: {e}"))?,
            _ => Json::Null,
        };
        let host = self.plugins.get_mut(pane).ok_or_else(|| "not shown".to_owned())?;
        let shown = Shown {
            tabs: host.tabs.clone(),
            open: host.open.clone(),
            fits: host.fits.borrow().iter().map(|(id, f)| (id.clone(), f.choice)).collect(),
        };
        match op {
            "observe" => Ok(host.pane.observe(&shown).to_string()),
            "scroll" => {
                if args.get("id").is_some_and(|id| !id.is_null()) {
                    return Err("not_clickable: a plugin pane scrolls as a whole, scroll takes no element".into());
                }
                let reply = self.plugin_op(pane, &serde_json::json!({"action": "scroll", "dy": args.get("dy"), "to": args.get("to")}), cx);
                if reply["ok"] == true { Ok(serde_json::json!({"scroll": reply["scroll"]}).to_string()) } else { Err("not_clickable: the pane has nothing to scroll, or no dy or to".into()) }
            }
            _ => {
                let plan = host.pane.plan(&shown, op, &args).map_err(|r| format!("{}: {}", r.code, r.message))?;
                let (element, done, did) = match plan {
                    Plan::Press(id) => (id.clone(), self.plugin_press(pane, &id, cx), "press"),
                    Plan::Set(id, value) => (id.clone(), self.plugin_set(pane, &id, value, cx), "set"),
                };
                cx.notify();
                if done { Ok(serde_json::json!({"element": element, "action": did}).to_string()) } else { Err(format!("unknown_element: {element} left the view")) }
            }
        }
    }

    /// Plugin pane `pane` as the `plugin` op answers: the script's state, error, reloads,
    /// restarts, components and feeds, whether it fills the pane, the hover held and the nodes the
    /// last draw lit, the last render's cost, the pane's own scroll (null when it fills the pane or
    /// has not laid out) and its embeds.
    pub fn plugin_state(&self, pane: &str) -> Json {
        self.plugins.get(pane).map_or(Json::Null, |host| host_state(host, self.plugin_embed_states(pane)))
    }
}

/// [`Client::plugin_state`] for `host`, with its `embeds` as the client lists them.
fn host_state(host: &PluginHost, embeds: Vec<Json>) -> Json {
    let p = &host.pane;
    serde_json::json!({
        "state": p.state_json(), "selected": host.select.selected_text(), "error": p.error(), "reloads": p.reloads(), "restarts": p.restarts(),
        "components": p.component_texts(), "feeds": p.feed_json(), "fills": p.fills_pane(),
        "hover": {"held": p.tree.hover_held, "lit": host.lit.borrow().iter().collect::<Vec<_>>()},
        "perf": {"update_ms": p.perf.update_ms, "view_ms": p.perf.view_ms, "reconcile_ms": p.perf.reconcile_ms, "nodes": p.perf.nodes, "renders": p.perf.renders,
            "frames": host.drew.frames.get(), "built": host.drew.built.get(), "cells": host.drew.cells.get()},
        "scroll": host.scroll_metrics().map(|m| m.json()),
        "embeds": embeds,
    })
}

impl Client {
    /// Plugin pane `pane` for a check: the `<plugin>/<pane>` it runs and the fields the `plugin` op's `state` answers with.
    pub fn plugin_preview_json(&self, pane: &str) -> Json {
        let Some(host) = self.plugins.get(pane) else { return Json::Null };
        let p = &host.pane;
        serde_json::json!({
            "runs": host.runs.0, "state": p.state_json(), "error": p.error(), "running": p.running(), "reloads": p.reloads(), "restarts": p.restarts(),
            "components": p.component_texts(), "feeds": p.feed_json(), "fills": p.fills_pane(), "cwd": p.context.get("cwd"),
            "fields": host.fields.iter().map(|(id, (_, _, text))| (id.clone(), Json::String(text.clone()))).collect::<serde_json::Map<_, _>>(),
            "open": host.open.iter().collect::<Vec<_>>(),
            "focus": {"keyboard": host.keyboard.get(), "held": host.focused_embed, "heard": host.focus_heard},
            "fits": host.fits.borrow().iter().map(|(id, f)| (id.clone(), serde_json::json!({"choice": f.choice, "width": f.width, "height": f.height}))).collect::<serde_json::Map<_, _>>(),
            "sliders": p.tree.all().filter(|n| n.component == "Slider").map(|n| (n.id.clone(), n.value().cloned().unwrap_or(Json::Null))).collect::<serde_json::Map<_, _>>(),
            "dates": p.tree.all().filter(|n| n.component == "DateTimeInput").map(|n| {
                let edit = host.dates.get(&n.id);
                let segs = wheel_plugin_view::date::segs(n.bool("enableDate").unwrap_or(true), n.bool("enableTime").unwrap_or(false));
                (n.id.clone(), serde_json::json!({"value": n.value(), "segments": segs.iter().map(|s| s.tag()).collect::<Vec<_>>(),
                    "segment": edit.map(|e| segs[e.segment.min(segs.len() - 1)].tag()), "typed": edit.map(|e| e.typed.clone()),
                    "keyboard": host.focused_embed.as_deref() == Some(n.id.as_str())}))
            }).collect::<serde_json::Map<_, _>>(),
            "sorts": host.sorts.iter().map(|(id, (k, asc))| (id.clone(), serde_json::json!({"key": k, "asc": asc}))).collect::<serde_json::Map<_, _>>(),
            "tables": p.tree.all().filter(|n| n.component == "Table").map(|n| {
                let sort = if n.action("sortAction").is_empty() { host.sorts.get(&n.id) } else { None };
                let lines: Vec<Json> = wheel_plugin_view::controls::table_lines(&p.tree, n, sort).into_iter().map(|l| match l {
                    wheel_plugin_view::controls::Line::Title(t) => serde_json::json!({"title": t}),
                    wheel_plugin_view::controls::Line::Row(r) => serde_json::json!({"row": p.tree.node(&r).map(|r| r.row_id.clone())}),
                }).collect();
                (n.id.clone(), Json::Array(lines))
            }).collect::<serde_json::Map<_, _>>(),
            "pending_feeds": host.feed_reqs.values().map(|(f, p)| format!("{f} {p}")).collect::<Vec<_>>(),
            "canvases": host.canvases.borrow().iter().map(|(id, c)| (id.clone(), c.borrow().json())).collect::<serde_json::Map<_, _>>(),
            "embeds": self.plugin_embeds_json(pane),
            "menu": self.plugin_menu.open.as_ref().filter(|(p, _)| p == pane).map(|_| self.plugin_menu.built.clone()),
            "color_panel": self.plugin_panels.color_for.as_ref().filter(|(at, _)| at == pane).map(|(_, id)| {
                let mut v = self.plugin_panels.color.as_ref().map_or(Json::Null, |c| c.state());
                v["component"] = id.clone().into();
                v["value"] = p.tree.node(id).and_then(|n| n.value()).cloned().unwrap_or(Json::Null);
                v
            }),
            "share": self.plugin_panels.share_for.as_ref().filter(|(at, _)| at == pane).map(|(_, id)| {
                let mut v = self.plugin_panels.share.state();
                v["component"] = id.clone().into();
                v
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wheel_plugin_view::host::{Fit, ScrollMetrics};

    #[test]
    fn a_page_draws_again_only_for_its_own_changes() {
        let mut hosts = PluginHosts::default();
        hosts.insert("p1".into(), PluginHost::default());
        hosts.insert("p2".into(), PluginHost::default());
        let changed = hosts.take_changed();
        assert!(changed("p1") && changed("p2"), "a new page draws");
        assert!(!hosts.take_changed()("p1"), "nothing changed since");
        let _ = hosts.get(&"p1".to_owned());
        hosts.values_mut_unmarked().for_each(|_| ());
        assert!(!hosts.take_changed()("p1"), "a read and the frame's bookkeeping change nothing");
        hosts.get_mut("p2");
        let changed = hosts.take_changed();
        assert!(changed("p2") && !changed("p1"), "a reach into one host marks that page alone");
        hosts.get_mut("p1");
        hosts.drew("p1");
        assert!(!hosts.take_changed()("p1"), "what a page's own draw changed is drawn");
        hosts.mark_all();
        assert!(hosts.take_changed()("p1"), "a change every page reads marks each");
        hosts.get_mut("p2").unwrap().width = Some(10.);
        let _ = hosts.take_changed();
        hosts.mark_where(|h| h.width.is_some());
        let changed = hosts.take_changed();
        assert!(changed("p2") && !changed("p1"), "a change some pages read marks those alone");
    }

    #[test]
    fn a_view_that_fits_shows_only_its_chosen_child() {
        let mut tree = wheel_luau::tree::ViewTree::new();
        tree.reconcile(&wheel_luau::PaneNode::from_json(serde_json::json!({"component": "Column", "children": [
            {"component": "ViewThatFits", "children": [{"component": "Text", "text": "wide"}, {"component": "Text", "text": "narrow"}]}]})).unwrap());
        let fits_id = tree.all().find(|n| n.component == "ViewThatFits").unwrap().id.clone();
        let [wide, narrow] = [0, 1].map(|i| tree.node(&fits_id).unwrap().children[i].id.clone());
        let mut fits = HashMap::new();
        assert!(fits_shows(&tree, &fits, &narrow), "before its first layout every child counts as shown");
        fits.insert(fits_id.clone(), Fit { choice: 0, width: 100., height: 20. });
        assert!(fits_shows(&tree, &fits, &wide) && !fits_shows(&tree, &fits, &narrow), "the chosen child shows, the other does not");
        assert!(fits_shows(&tree, &fits, &fits_id), "the ViewThatFits itself shows");
        assert!(fits_shows(&tree, &fits, &format!("{wide}@child/Text0")) && !fits_shows(&tree, &fits, &format!("{narrow}@child/Text0")), "a component inside a child's property goes with that child");
    }

    #[test]
    fn a_scroll_reads_dy_before_to() {
        assert_eq!(ScrollTo::from_args(&serde_json::json!({"dy": 100.0, "to": "top"})), Some(ScrollTo::By(100.)));
        assert_eq!(ScrollTo::from_args(&serde_json::json!({"dy": -3})), Some(ScrollTo::By(-3.)));
        assert_eq!(ScrollTo::from_args(&serde_json::json!({"to": "top"})), Some(ScrollTo::Top));
        assert_eq!(ScrollTo::from_args(&serde_json::json!({"to": "bottom"})), Some(ScrollTo::Bottom));
        assert_eq!(ScrollTo::from_args(&serde_json::json!({"to": "middle"})), None);
        assert_eq!(ScrollTo::from_args(&serde_json::json!({"dy": "100"})), None);
        assert_eq!(ScrollTo::from_args(&serde_json::json!({})), None);
    }

    #[test]
    fn a_scroll_stays_between_the_top_and_the_bottom() {
        assert_eq!(ScrollTo::Top.target(250., 800.), 0.);
        assert_eq!(ScrollTo::Bottom.target(0., 800.), 800.);
        assert_eq!(ScrollTo::By(100.).target(0., 800.), 100.);
        assert_eq!(ScrollTo::By(100.).target(750., 800.), 800.);
        assert_eq!(ScrollTo::By(-100.).target(40., 800.), 0.);
        // A page shorter than the pane does not scroll at all.
        assert_eq!(ScrollTo::Bottom.target(0., -5.), 0.);
        assert_eq!(ScrollTo::By(30.).target(0., 0.), 0.);
    }

    #[test]
    fn scroll_metrics_come_from_the_laid_out_scroll() {
        assert_eq!(ScrollMetrics::from_layout(-120., 900., 600.), Some(ScrollMetrics { offset: 120., content: 1500., visible: 600. }));
        assert_eq!(ScrollMetrics::from_layout(0., 0., 600.), Some(ScrollMetrics { offset: 0., content: 600., visible: 600. }));
        // Not laid out yet: SwiftUI has reported nothing either.
        assert_eq!(ScrollMetrics::from_layout(0., 0., 0.), None);
        let j = ScrollMetrics { offset: 1., content: 2., visible: 3. }.json();
        assert_eq!((j["offset"].as_f64(), j["content"].as_f64(), j["visible"].as_f64()), (Some(1.), Some(2.), Some(3.)));
    }

    #[test]
    fn the_state_reply_has_every_field() {
        let mut host = PluginHost::default();
        host.pane.load(r#"return { view = function() return ui.Column{ ui.Button{ child = ui.Text("Go"), variant = "borderless" } } end }"#, Default::default(), "t.luau");
        host.lit.borrow_mut().insert("b".into());
        host.lit.borrow_mut().insert("a".into());
        assert!(host.pane.error().is_none(), "{:?}", host.pane.error());
        let reply = host_state(&host, vec![]);
        let keys: std::collections::BTreeSet<&str> = reply.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["components", "embeds", "error", "feeds", "fills", "hover", "perf", "reloads", "restarts", "scroll", "selected", "state"].into_iter().collect());
        assert_eq!(reply["hover"], serde_json::json!({"held": null, "lit": ["a", "b"]}));
        assert!(reply["scroll"].is_null(), "an unlaid page reports no scroll: {}", reply["scroll"]);
        for k in ["update_ms", "view_ms", "reconcile_ms", "nodes", "renders", "frames", "built", "cells"] {
            assert!(reply["perf"][k].is_number(), "perf.{k}: {}", reply["perf"]);
        }
        assert!(reply["state"].is_string() && reply["components"].is_array() && reply["feeds"].is_object(), "{reply}");
    }
}

/// `picked` as paths on the machine wheeld runs on: this Mac's own paths when wheeld is here, else each file uploaded to
/// wheeld as `pane`'s upload, stopping at the first that fails (the ones that arrived, and why the rest did not).
async fn stored_paths(endpoint: &crate::daemon::Endpoint, pane: &str, picked: Vec<std::path::PathBuf>) -> (Vec<String>, Option<String>) {
    if picked.is_empty() || endpoint.remote.is_none() {
        return (picked.iter().map(|p| p.to_string_lossy().into_owned()).collect(), None);
    }
    let (done, answer) = futures::channel::oneshot::channel();
    let (target, ep) = (pane.to_owned(), endpoint.clone());
    std::thread::spawn(move || {
        let mut stored = vec![];
        let mut error = None;
        for path in &picked {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match crate::composer::upload(&ep, path, format!("/uploads/{target}/{}", wheel_proto::hosts::query_value(&name))) {
                Ok(at) => stored.push(at),
                Err(why) => {
                    error = Some(format!("{name}: {why}"));
                    break;
                }
            }
        }
        let _ = done.send((stored, error));
    });
    answer.await.unwrap_or_default()
}

/// The key a drop target is held under in `Client::file_drag`: `plugin:<pane>:<node>:<modifier index>`.
fn drop_key(pane: &str, id: &str, i: usize) -> String {
    format!("plugin:{pane}:{id}:{i}")
}

/// The pane, node and modifier a [`drop_key`] names.
fn parse_drop_key(key: &str) -> Option<(String, String, usize)> {
    let (rest, i) = key.strip_prefix("plugin:")?.rsplit_once(':')?;
    let (pane, id) = rest.split_once(':')?;
    Some((pane.to_owned(), id.to_owned(), i.parse().ok()?))
}

#[cfg(test)]
mod drop_key_tests {
    use super::*;

    #[test]
    fn a_drop_key_names_its_pane_node_and_modifier() {
        let key = drop_key("p12", "root/=a:b@child/Column0", 3);
        assert_eq!(parse_drop_key(&key), Some(("p12".into(), "root/=a:b@child/Column0".into(), 3)));
        assert_eq!(parse_drop_key("term:p1"), None);
        assert_eq!(parse_drop_key("agent7"), None);
    }
}
