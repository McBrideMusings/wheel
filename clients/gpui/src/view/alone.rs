//! `wheel pane shot` and the page commands (`eval`, `observe`, `click` and the rest) on a pane no window draws: in a space no window shows, in the tray, or in a
//! window parked on another wheeld. The app opens a window nobody sees and nothing reaches (clear,
//! past every screen's edge, behind every window, never key; `appkit::window::run_unseen`), whose
//! client draws that one pane alone at the size it last had, cuts its picture once the pane and the
//! web pages it holds have loaded, answers wheeld and closes. That client reports no view, offers to render nothing,
//! sizes no terminal and answers no program's query, so nothing a person sees or a program reads
//! changes. `wheel pane feed` on such a pane is sent from the same kind of window (ADR-0083).
use super::*;
use crate::daemon::Outbox;
use std::cell::RefCell;
use std::time::{Duration, Instant};

/// A pane a client draws alone, in a window nobody sees.
pub struct Solo {
    pub pane: String,
    /// The window stays for `wheel pane`'s commands, so its page reports its console and sound.
    pub kept: bool,
    /// wheeld's requests running in it, which keep it open until each is answered.
    pub running: HashSet<u64>,
    /// Where word of a feed goes: the subscription wheeld asked to send it.
    pub feed_out: Option<Outbox>,
    /// The pane's size in window points, its title row included.
    pub size: (f32, f32),
}

/// The size of a pane no window has drawn and no grid places: the tray's.
const DEFAULT_SIZE: (f32, f32) = (960., 640.);
/// How long the pane has to load before it is drawn as it is: inside wheeld's 15 s for an answer.
const LOAD_WAIT: Duration = Duration::from_secs(10);
/// The same for `where`, inside wheeld's 3 s for its answer.
const WHERE_WAIT: Duration = Duration::from_secs(2);
/// How long the pane has to load before it is fed as it is: inside wheeld's 10 s for a feed's
/// first picture.
const FEED_WAIT: Duration = Duration::from_secs(5);
/// How long a kept page stays after the last command that used it.
const IDLE: Duration = Duration::from_secs(600);
/// How often a kept page that nothing changes checks whether it is still wanted.
const KEPT_TICK: Duration = Duration::from_secs(5);

/// Who answers wheeld for a pane drawn alone: a subscription to that wheeld, a window's or the
/// server directory's, so a wheeld no window shows is answered too.
#[derive(Clone)]
pub struct Drawer {
    pub endpoint: Endpoint,
    pub out: Outbox,
    /// The size the pane's layout gives it, for one no window has drawn.
    pub size: (f32, f32),
}

impl Drawer {
    fn server(&self) -> &str {
        self.endpoint.server()
    }
    fn refuse(&self, id: u64, message: String) {
        let _ = self.out.send(crate::daemon::frame(&ClientMsg::RenderRefused { id, message }));
    }
    fn answer(&self, id: u64, result: Result<Vec<u8>, String>) {
        match result {
            Ok(png) => self.out.put_render(id, None, png),
            Err(message) => self.refuse(id, message),
        }
    }
    fn log(&self, line: String) {
        wheel_gpui_core::say!(wheel_gpui_core::applog::area::APP, "{line}");
    }
}

impl Client {
    /// This window as the one answering for `pane` drawn alone.
    pub fn drawer(&self, pane: &str) -> Drawer {
        Drawer { endpoint: self.endpoint.clone(), out: self.out.clone(), size: self.layout_size(pane) }
    }
    /// Make this client draw `pane` alone, `size` big, keeping the window silent toward wheeld.
    pub fn start_solo(&mut self, pane: &str, size: (f32, f32)) {
        self.solo = Some(Solo { pane: pane.to_owned(), kept: false, running: HashSet::new(), feed_out: None, size });
        self.win.sidebar_open = false;
        self.win.mode = "spaces".into();
    }
    pub fn is_solo(&self) -> bool {
        self.solo.is_some()
    }
    /// Whether this window has `pane`'s browser or served page loaded, shown or not.
    fn holds_page(&self, pane: &str) -> bool {
        self.opened.contains_key(pane)
    }
    /// wheeld's `id` runs in this window drawn alone, or has been answered.
    fn running(&mut self, id: u64) {
        if let Some(solo) = &mut self.solo {
            solo.running.insert(id);
        }
    }
    pub(super) fn ran(&mut self, id: u64) {
        if let Some(solo) = &mut self.solo {
            solo.running.remove(&id);
        }
    }
    /// The pane a kept window draws is gone from the layout, or holds nothing a command reads and
    /// is not `fed`.
    fn lost_solo(&self, fed: bool) -> bool {
        self.link == Link::Up && !self.awaiting_layout && !self.spaces.is_empty() && !self.solo_leaf().is_some_and(|l| fed || l.kind == "browser" || l.kind == "plugin")
    }
    /// Run `wheel pane`'s `action` on this window's `pane` and answer wheeld's `id`.
    fn inspect_here(&mut self, id: u64, pane: &str, action: &str, arg: Option<&str>, cx: &mut Context<Self>) {
        self.open_waiting_view(pane);
        if self.opened.get(pane).map(String::as_str) == Some("browser") {
            self.native.inspect(id, pane, action, arg);
        } else if self.plugins.contains_key(pane) {
            // A plugin pane is read and driven from its view tree (`wheel_luau::drive`).
            self.plugin_inspects.push((id, pane.to_owned(), action.to_owned(), arg.map(str::to_owned)));
            self.run_plugin_inspects(cx);
            self.ran(id);
        } else {
            self.ran(id);
            self.send(&ClientMsg::RenderRefused { id, message: "not shown".into() });
        }
        cx.notify();
    }
    /// The leaf drawn alone, wherever its space holds it: grid, card or tray.
    pub(super) fn solo_leaf(&self) -> Option<&Leaf> {
        let pane = &self.solo.as_ref()?.pane;
        self.spaces.iter().flat_map(|s| s.all()).find(|l| &l.id == pane)
    }
    /// A layout arrived: the space shown is the one holding the pane, placed in a window or not.
    pub(super) fn solo_follow(&mut self) {
        let Some(pane) = self.solo.as_ref().map(|s| s.pane.clone()) else { return };
        if let Some(space) = self.spaces.iter().find(|s| s.all().any(|l| l.id == pane)) {
            self.space_id = Some(space.id.clone());
        }
    }
    /// The one layer drawn alone: the pane at the grid's top left, at its own size.
    pub(super) fn solo_layers(&self) -> Vec<Layer> {
        let (Some(solo), Some(leaf)) = (&self.solo, self.solo_leaf()) else { return vec![] };
        let area = self.grid_area();
        let rect = Rect { x: area.x, y: area.y, w: solo.size.0, h: solo.size.1 };
        vec![Layer { card: None, leaves: vec![Placed { leaf: leaf.clone(), rect }], dividers: vec![] }]
    }
    /// The window size that holds the pane: the grid's inset beside it, the title row above and the
    /// bottom row below (`grid_area` with the sidebar closed).
    fn solo_viewport(&self) -> Option<(f32, f32)> {
        let solo = self.solo.as_ref()?;
        let inset = crate::racks::desktop::PANE_GAP;
        Some(((solo.size.0 + 2. * inset).ceil(), (solo.size.1 + HEADER + BOTTOM).ceil()))
    }
    /// wheeld attached a term at `cols` x `rows`: the term drawn alone takes that grid, never sending
    /// it, and the pane grows or shrinks to hold it.
    pub(super) fn solo_term_attached(&mut self, term: &str, cols: u16, rows: u16) {
        let Some(pane) = self.solo.as_ref().map(|s| s.pane.clone()) else { return };
        let Some(p) = self.terms.panes.get(&pane).filter(|p| p.term == term) else { return };
        let cell = p.cell;
        if let Some(model) = self.terms.models.get_mut(term) {
            // The resize it would send is dropped: only a window the person sees sizes a term.
            let _ = model.resize(cols, rows, cell);
        }
        let w = (f64::from(cols) * cell.width + 2. * wheel_gpui_core::terminal::PADDING_X).ceil() as f32 + 2.;
        let h = (f64::from(rows) * cell.height + 2. * wheel_gpui_core::terminal::PADDING_Y).ceil() as f32 + TITLE + 2.;
        if let Some(solo) = &mut self.solo {
            solo.size = (w, h);
        }
    }
    /// What the pane drawn alone still waits for before its picture is what it shows; None once it
    /// has loaded. Err when it cannot be drawn at all.
    fn solo_waiting(&self) -> Result<Option<String>, String> {
        let Some(solo) = &self.solo else { return Err("no pane to draw".into()) };
        if self.link != Link::Up || self.awaiting_layout || self.spaces.is_empty() {
            return Ok(Some("wheeld's layout".into()));
        }
        let Some(leaf) = self.solo_leaf() else { return Err(format!("no pane {}", solo.pane)) };
        if !self.drawn_now.contains(&leaf.id) {
            return Ok(Some("its first frame".into()));
        }
        let waiting = match leaf.kind.as_str() {
            _ if leaf.served_page().is_some() => (!page_loaded(&self.native.status()["panes"][leaf.id.as_str()])).then(|| "its page".to_owned()),
            "terminal" => {
                let model = leaf.term.as_ref().and_then(|t| self.terms.models.get(t));
                (!model.is_some_and(|m| m.replayed())).then(|| "its terminal's screen".to_owned())
            }
            "plugin" if !self.plugins.get(&leaf.id).is_some_and(|h| h.settled()) => Some("its script and feeds".to_owned()),
            // A WebView's page loads after the script settles; the shot waits for it, as a web pane's does.
            "plugin" if self.images.waiting() => Some("its pictures".to_owned()),
            "plugin" => self.embed_pages_loading(&leaf.id),
            "agent" => leaf.agent.as_ref().filter(|a| !self.transcripts.get(*a).is_some_and(|t| t.attaches > 0)).map(|_| "its conversation".to_owned()),
            "browser" => (!page_loaded(&self.native.status()["panes"][leaf.id.as_str()])).then(|| "its page".to_owned()),
            _ => None,
        };
        // The pictures the pane drew come from wheeld after its first frame; each answer, loaded or failed, ends the wait.
        Ok(waiting.or_else(|| self.images.unanswered().then(|| "its pictures".to_owned())))
    }
    /// The first WebView embed that plugin pane `pane`'s page drew whose page has not loaded, as
    /// what the shot waits for; None once each has. Only a WebView that opens a page counts: one on
    /// a url, or on an artifact wheeld has not refused and that is near enough to hold its page.
    fn embed_pages_loading(&self, pane: &str) -> Option<String> {
        use super::plugin_embeds::{WebChoice, web_choice};
        use wheel_plugin_view::embed_key;
        let host = self.plugins.get(pane)?;
        // The frame just painted counts too: `counted` is only set as the next frame begins.
        let painted = Some(self.frames);
        let drawn: Vec<String> = host.pane.tree.all()
            .filter(|n| n.component == "WebView")
            .filter(|n| {
                let Some(e) = host.native.embeds.get(&n.id).filter(|e| e.counted || e.drawn.get() == painted) else { return false };
                match web_choice(n.string("url").unwrap_or(""), n.string("artifact").unwrap_or("")) {
                    WebChoice::Url(_) => true,
                    WebChoice::Artifact(_) => e.artifact.as_ref().is_some_and(|a| a.error.is_none()),
                    WebChoice::Note(_) => false,
                }
            })
            .map(|n| embed_key(pane, &n.id))
            .collect();
        if drawn.is_empty() {
            return None;
        }
        first_unloaded(&drawn, &self.native.status()["panes"]).map(|key| format!("its web view {key}"))
    }
}

/// Whether a page's entry in the pane host's status has finished or failed a load and is not loading again.
fn page_loaded(page: &serde_json::Value) -> bool {
    let tried = page["loads"].as_array().is_some_and(|l| !l.is_empty()) || page["failures"].as_u64().is_some_and(|n| n > 0);
    tried && page["loading"] != true
}

/// The first of `keys` whose page in `panes` (the host status's) has not loaded; a key with no page yet counts as unloaded.
fn first_unloaded<'a>(keys: &'a [String], panes: &serde_json::Value) -> Option<&'a str> {
    keys.iter().map(String::as_str).find(|key| !page_loaded(&panes[*key]))
}

/// wheeld asked for a picture of `pane` (render `id`) and no window of `drawer`'s app draws it:
/// picture the page some window holds, else draw the pane alone in a window nobody sees, and
/// answer through `drawer`, which the connection's router waits on for this `id`.
pub fn draw_alone(cx: &mut App, drawer: Drawer, id: u64, pane: String, full: bool) {
    let server = drawer.server().to_owned();
    // A page a parked window holds is pictured where it is: a new one would not be the page driven.
    if let Some(held) = holder(cx, &server, &pane).filter(|h| h.read(cx).holds_page(&pane)) {
        cx.spawn(async move |cx| {
            let receive = held.update(cx, |c, _| c.render_native_owned(&pane, full));
            let result = receive.await.unwrap_or_else(|_| Err("the page view did not answer".into()));
            drawer.answer(id, result);
        })
        .detach();
        return;
    }
    // A shot uses the page kept for the commands; with none it opens a window for this picture only.
    let kept = kept(&server, &pane);
    let temporary = kept.is_none();
    let (window, client) = match kept.map_or_else(|| open_alone(cx, &drawer, &pane, &format!("alone-{id}"), &format!("shot {id}")), Ok) {
        Ok(opened) => opened,
        Err(message) => {
            drawer.log(format!("pane {pane}: shot {id} refused: {message}"));
            return drawer.refuse(id, message);
        }
    };
    let any: gpui::AnyWindowHandle = window.into();
    client.update(cx, |c, _| c.running(id));
    if !temporary {
        touch(&server, &pane);
    }
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let result = match settle(&client, window, LOAD_WAIT, cx).await {
            Err(message) => Err(message),
            // Loaded, or out of time: what it draws now is the picture.
            Ok(rest) => {
                if let Some(what) = rest {
                    drawer.log(format!("pane {pane}: drawn alone while still waiting for {what} after {}s", LOAD_WAIT.as_secs()));
                }
                picture(&client, any, &pane, full, cx).await
            }
        };
        match &result {
            Ok(png) => drawer.log(format!("pane {pane}: shot {id} drawn alone, {} bytes, in {} ms", png.len(), started.elapsed().as_millis())),
            Err(message) => drawer.log(format!("pane {pane}: shot {id} refused: {message}")),
        }
        drawer.answer(id, result);
        client.update(cx, |c, _| c.ran(id));
        if temporary {
            let _ = any.update(cx, |_, window, _| window.remove_window());
        }
    })
    .detach();
}

/// `wheel pane eval|dom|shot --selector|record|observe|click|type|set|key|scroll|where` and `page`,
/// asked of `drawer`: run in the window that holds the pane's page, shown or not, else in a page
/// nobody sees that stays for the next command, so `observe` then `click` act on one page.
pub fn inspect(cx: &mut App, drawer: Drawer, id: u64, pane: String, action: String, arg: Option<String>) {
    let server = drawer.server().to_owned();
    // A fed pane's commands act on what its watcher sees: the page drawn alone.
    if !feed_wants(&server, &pane) && let Some(held) = holder(cx, &server, &pane) {
        // The window's page is the pane's now: a second, unseen one would run beside it.
        close_kept(cx, &server, &pane);
        held.update(cx, |c, cx| c.inspect_here(id, &pane, &action, arg.as_deref(), cx));
        return;
    }
    let (window, client) = match kept(&server, &pane).map_or_else(|| keep(cx, &drawer, &server, &pane), Ok) {
        Ok(kept) => kept,
        Err(message) => {
            drawer.log(format!("pane {pane}: {action} {id} refused: {message}"));
            return drawer.refuse(id, message);
        }
    };
    touch(&server, &pane);
    client.update(cx, |c, _| c.running(id));
    cx.spawn(async move |cx| {
        let ready = KEPT.with_borrow(|k| k.get(&(server.clone(), pane.clone())).is_some_and(|k| k.ready));
        if !ready {
            // wheeld gives `where` 3 s, so it answers with the page it is on its way to.
            let wait = if action == "where" { WHERE_WAIT } else { LOAD_WAIT };
            match settle(&client, window, wait, cx).await {
                Err(message) => {
                    client.update(cx, |c, _| c.ran(id));
                    return drawer.refuse(id, message);
                }
                Ok(None) => mark_ready(&server, &pane),
                Ok(Some(what)) => {
                    drawer.log(format!("pane {pane}: {action} {id} run while still waiting for {what}"));
                    if wait == LOAD_WAIT {
                        mark_ready(&server, &pane);
                    }
                }
            }
        }
        client.update(cx, |c, cx| c.inspect_here(id, &pane, &action, arg.as_deref(), cx));
    })
    .detach();
}

/// A feed sent from a pane drawn alone.
struct AloneFeed {
    pane: String,
    /// The pane has loaded and its client was told to send pictures.
    started: bool,
}

thread_local! {
    /// By wheeld and feed.
    static FEEDS: RefCell<HashMap<(String, u64), AloneFeed>> = RefCell::default();
}

/// Feed `id` of `server`'s wheeld is over.
pub(super) fn forget_feed(server: &str, id: u64) {
    FEEDS.with_borrow_mut(|f| f.remove(&(server.to_owned(), id)));
}

fn feed_wants(server: &str, pane: &str) -> bool {
    FEEDS.with_borrow(|f| f.iter().any(|((s, _), f)| s == server && f.pane == pane))
}

/// wheeld's word about a feed no window of `drawer`'s app can send: `feed_start`, `feed_stop` or
/// `feed_input`.
pub fn feed_alone(cx: &mut App, drawer: Drawer, message: &ServerMsg) {
    let server = drawer.server().to_owned();
    let of = |id: u64| FEEDS.with_borrow(|f| f.get(&(server.clone(), id)).map(|f| f.pane.clone())).and_then(|pane| kept(&server, &pane).map(|k| (pane, k.1)));
    match message {
        ServerMsg::FeedStart { id, pane } => start_feed(cx, drawer, *id, pane.clone()),
        ServerMsg::FeedStop { id } => {
            if let Some((pane, client)) = of(*id) {
                client.update(cx, |c, _| c.on_feed_message(message));
                touch(&server, &pane);
            }
            forget_feed(&server, *id);
        }
        ServerMsg::FeedInput { id, input, .. } => match of(*id) {
            Some((_, client)) => {
                client.update(cx, |c, _| c.on_feed_message(message));
            }
            None => {
                let error = Some("the pane is not being fed".to_owned());
                let _ = drawer.out.send(crate::daemon::frame(&ClientMsg::FeedInputDone { id: *id, input: *input, error }));
            }
        },
        _ => {}
    }
}

/// Draw `pane` alone, or take the page already kept for it, and send feed `id` from there.
fn start_feed(cx: &mut App, drawer: Drawer, id: u64, pane: String) {
    let server = drawer.server().to_owned();
    let out = drawer.out.clone();
    let end = move |message: String| {
        let _ = out.send(crate::daemon::frame(&ClientMsg::FeedEnded { id, message }));
    };
    if pane == super::pane_feed::APP {
        return end("no window of the app shows this wheeld".into());
    }
    let (window, client) = match kept(&server, &pane).map_or_else(|| keep(cx, &drawer, &server, &pane), Ok) {
        Ok(kept) => kept,
        Err(message) => {
            drawer.log(format!("pane {pane}: feed refused: {message}"));
            return end(message);
        }
    };
    client.update(cx, |c, _| {
        if let Some(solo) = &mut c.solo {
            solo.feed_out = Some(drawer.out.clone());
        }
    });
    let key = (server.clone(), id);
    FEEDS.with_borrow_mut(|f| f.insert(key.clone(), AloneFeed { pane: pane.clone(), started: false }));
    touch(&server, &pane);
    cx.spawn(async move |cx| {
        if !KEPT.with_borrow(|k| k.get(&(server.clone(), pane.clone())).is_some_and(|k| k.ready)) {
            match settle(&client, window, FEED_WAIT, cx).await {
                Err(message) => {
                    if FEEDS.with_borrow_mut(|f| f.remove(&key)).is_some() {
                        end(message);
                    }
                    return;
                }
                Ok(None) => mark_ready(&server, &pane),
                // Fed as it is: the watcher sees the rest load.
                Ok(Some(_)) => {}
            }
        }
        cx.update(|cx| {
            // Stopped, or its window closed, while the pane loaded.
            if !FEEDS.with_borrow_mut(|f| f.get_mut(&key).map(|f| f.started = true).is_some()) {
                return;
            }
            let started = window.with_client(cx, &client, |c, window, cx| {
                c.on_feed_message(&ServerMsg::FeedStart { id, pane: pane.clone() });
                c.run_pane_feeds(window, cx);
            });
            if let Err(e) = started {
                FEEDS.with_borrow_mut(|f| f.remove(&key));
                end(format!("the window closed ({e})"));
            }
        });
    })
    .detach();
}

/// The link to `server` went down, and every feed with it.
pub fn drop_alone_feeds(server: &str) {
    FEEDS.with_borrow_mut(|f| f.retain(|(s, _), _| s != server));
}

/// Whether a window of the app draws `pane` now or holds its page, so it can send the pane itself.
fn window_has(cx: &App, server: &str, pane: &str) -> bool {
    holder(cx, server, pane).is_some_and(|c| {
        let c = c.read(cx);
        c.holds_page(pane) || (!c.parked && c.drawn_now.contains(pane))
    })
}

/// The app's client that holds `pane` of `server`'s wheeld: the window drawing it now, else any
/// window, parked or showing another space, that has its page or its plugin's view.
fn holder(cx: &App, server: &str, pane: &str) -> Option<gpui::Entity<Client>> {
    let clients: Vec<_> = crate::window_handles()
        .into_iter()
        .flat_map(|(_, w)| w.shown(cx).ok().into_iter().chain(w.others(cx)))
        .filter(|c| c.read(cx).server() == server)
        .collect();
    let drawn = clients.iter().find(|c| {
        let c = c.read(cx);
        !c.parked && c.drawn_now.contains(pane)
    });
    drawn.or_else(|| clients.iter().find(|c| c.read(cx).holds_page(pane) || c.read(cx).plugins.contains_key(pane))).cloned()
}

/// A page kept in a window nobody sees, for a pane no window holds.
struct Kept {
    window: ClientWindow,
    client: gpui::Entity<Client>,
    used: Instant,
    /// The pane has loaded once, so a command runs at once.
    ready: bool,
}

thread_local! {
    /// By wheeld and pane.
    static KEPT: RefCell<HashMap<(String, String), Kept>> = RefCell::default();
}

fn kept(server: &str, pane: &str) -> Option<(ClientWindow, gpui::Entity<Client>)> {
    KEPT.with_borrow(|k| k.get(&(server.to_owned(), pane.to_owned())).map(|k| (k.window, k.client.clone())))
}

fn touch(server: &str, pane: &str) {
    KEPT.with_borrow_mut(|k| {
        if let Some(k) = k.get_mut(&(server.to_owned(), pane.to_owned())) {
            k.used = Instant::now();
        }
    });
}

fn mark_ready(server: &str, pane: &str) {
    KEPT.with_borrow_mut(|k| {
        if let Some(k) = k.get_mut(&(server.to_owned(), pane.to_owned())) {
            k.ready = true;
        }
    });
}

/// Close the page kept for `pane`, unless a request is still running in it; one that has had no
/// command for [`IDLE`] closes all the same, so a page that never answers does not stay.
fn close_kept(cx: &mut App, server: &str, pane: &str) {
    let busy = KEPT.with_borrow(|k| k.get(&(server.to_owned(), pane.to_owned())).filter(|k| k.used.elapsed() < IDLE).map(|k| k.client.clone()))
        .is_some_and(|c| c.read(cx).solo.as_ref().is_some_and(|s| !s.running.is_empty()));
    if busy {
        return;
    }
    let Some(kept) = KEPT.with_borrow_mut(|k| k.remove(&(server.to_owned(), pane.to_owned()))) else { return };
    // A feed sent from it ends with it, started or still loading; the watcher asks again.
    let fed: Vec<u64> = FEEDS.with_borrow_mut(|f| {
        let ids = f.iter().filter(|((s, _), f)| s == server && f.pane == pane).map(|((_, id), _)| *id).collect::<Vec<_>>();
        f.retain(|(s, _), f| s != server || f.pane != pane);
        ids
    });
    kept.client.update(cx, |c, _| {
        for id in fed {
            c.send_feed(&ClientMsg::FeedEnded { id, message: "the app stopped drawing the pane out of sight; watch it again".into() });
        }
        c.drop_feeds();
    });
    wheel_gpui_core::say!(wheel_gpui_core::applog::area::APP, "pane {pane}: its unseen page is closed");
    let _ = gpui::AnyWindowHandle::from(kept.window).update(cx, |_, window, _| window.remove_window());
}

/// Open the page kept for `pane`, and draw its window on every change until it goes unused for
/// [`IDLE`], a window of the person's takes the pane, or the pane goes.
fn keep(cx: &mut App, drawer: &Drawer, server: &str, pane: &str) -> Result<(ClientWindow, gpui::Entity<Client>), String> {
    let (window, client) = open_alone(cx, drawer, pane, &format!("kept-{pane}"), &format!("kept-{pane}"))?;
    client.update(cx, |c, _| {
        if let Some(solo) = &mut c.solo {
            solo.kept = true;
        }
    });
    let key = (server.to_owned(), pane.to_owned());
    KEPT.with_borrow_mut(|k| k.insert(key.clone(), Kept { window, client: client.clone(), used: Instant::now(), ready: false }));
    let (wake, mut woken) = futures::channel::mpsc::unbounded::<()>();
    let watch = cx.observe(&client, move |_, _| {
        let _ = wake.unbounded_send(());
    });
    let any: gpui::AnyWindowHandle = window.into();
    let opened = (window, client.clone());
    cx.spawn(async move |cx| {
        let _watch = watch;
        loop {
            let tick = cx.background_executor().timer(KEPT_TICK);
            futures::future::select(futures::StreamExt::next(&mut woken), tick).await;
            // Changes that arrive together are drawn once.
            cx.background_executor().timer(Duration::from_millis(100)).await;
            while woken.try_recv().is_ok() {}
            let done = cx.update(|cx| {
                let (server, pane) = &key;
                let Some(used) = KEPT.with_borrow(|k| k.get(&key).filter(|k| k.window == window).map(|k| k.used)) else { return true };
                // A feed still loading, or one its client is sending.
                let fed = FEEDS.with_borrow(|f| f.iter().any(|((s, _), f)| s == server && &f.pane == pane && (!f.started || client.read(cx).fed(pane))));
                let gone = client.read(cx).lost_solo(fed);
                // A hidden window's plugin host does not take a fed pane: it draws no picture of it.
                let taken = if fed { window_has(cx, server, pane) } else { holder(cx, server, pane).is_some() };
                if (!fed && used.elapsed() >= IDLE) || gone || taken {
                    close_kept(cx, server, pane);
                    if kept(server, pane).is_none() {
                        return true;
                    }
                }
                draw(&client, any, cx).is_err()
            });
            if done {
                break;
            }
        }
    })
    .detach();
    Ok(opened)
}

/// Open a window nobody sees whose client draws `pane` alone, at the size it last had.
fn open_alone(cx: &mut App, drawer: &Drawer, pane: &str, name: &str, what: &str) -> Result<(ClientWindow, gpui::Entity<Client>), String> {
    let endpoint = drawer.endpoint.clone();
    let size = last_size(cx, drawer.server(), pane).unwrap_or(drawer.size);
    drawer.log(format!("pane {pane}: {what} drawn alone at {}x{}", size.0, size.1));
    let (send, incoming) = crate::connection(&endpoint).subscribe();
    let window_id = format!("gpui-{}-{name}", std::process::id());
    let bounds = Bounds { origin: gpui::point(px(0.), px(0.)), size: gpui::size(px(size.0 + 32.), px(size.1 + HEADER + BOTTOM)) };
    let window = ClientWindow::open(
        cx,
        gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
            focus: false,
            show: false,
            titlebar: Some(gpui::TitlebarOptions { title: None, appears_transparent: true, traffic_light_position: None }),
            ..Default::default()
        },
        |_, cx| crate::new_client(cx, window_id, send, endpoint, None, None, true, |c| c.start_solo(pane, size)),
    )
    .map_err(|e| format!("no window to draw it in ({e})"))?;
    let client = window.shown(cx).map_err(|e| format!("no window to draw it in ({e})"))?;
    if let Err(e) = crate::attach_host(cx, window, client.clone(), true) {
        let _ = window.update(cx, |_, w, _| w.remove_window());
        return Err(format!("no pane host to draw it in ({e})"));
    }
    // On screen where nobody sees it, so WebKit runs its pages' animation frames (a WebGL page draws only in them).
    crate::appkit::window::run_unseen(client.read(cx).native.ns_view());
    crate::pump(cx, window, client.clone(), incoming);
    Ok((window, client))
}

/// Draw the window of a pane drawn alone, size it to the pane, and say what the pane still waits for.
fn draw(client: &gpui::Entity<Client>, any: gpui::AnyWindowHandle, cx: &mut App) -> Result<Option<String>, String> {
    any.update(cx, |_, window, cx| {
        wheel_views::terminal::draw_whole(window, cx);
        client.update(cx, |c, _| {
            let waiting = c.solo_waiting()?;
            if let Some((w, h)) = c.solo_viewport() {
                let now = window.viewport_size();
                if (f32::from(now.width) - w).abs() > 0.5 || (f32::from(now.height) - h).abs() > 0.5 {
                    // AppKit applies it later; its bounds change wakes the drawing again.
                    window.resize(gpui::size(px(w), px(h)));
                    return Ok(Some("the window's size".to_owned()));
                }
            }
            Ok(waiting)
        })
    })
    .map_err(|e| format!("the window closed ({e})"))?
}

/// Draw until the pane has loaded, or for `wait`: Some is what it still waited for when time ran out.
async fn settle(client: &gpui::Entity<Client>, window: ClientWindow, wait: Duration, cx: &mut gpui::AsyncApp) -> Result<Option<String>, String> {
    // Every change the client makes wakes the drawing: a never-shown window draws no frame of its own.
    let (wake, mut woken) = futures::channel::mpsc::unbounded::<()>();
    let on_change = wake.clone();
    let watch = cx.update(|cx| {
        cx.observe(client, move |_, _| {
            let _ = on_change.unbounded_send(());
        })
    });
    let on_bounds = wake.clone();
    let bounds = window.update(cx, |_, window, cx| {
        cx.observe_window_bounds(window, move |_, _, _| {
            let _ = on_bounds.unbounded_send(());
        })
    });
    let any: gpui::AnyWindowHandle = window.into();
    let started = Instant::now();
    let timer = cx.background_executor().timer(wait);
    let deadline = wake.clone();
    cx.background_executor()
        .spawn(async move {
            timer.await;
            let _ = deadline.unbounded_send(());
        })
        .detach();
    let _ = wake.unbounded_send(());
    let result = loop {
        if futures::StreamExt::next(&mut woken).await.is_none() {
            break Err("the drawing stopped".into());
        }
        while woken.try_recv().is_ok() {}
        let waiting = cx.update(|cx| {
            let mut waiting = draw(client, any, cx)?;
            if waiting.is_none() {
                // An img draws nothing until GPUI has decoded its picture: wake when every decode has.
                let decodes = client.update(cx, |c, cx| c.images.decoding(cx));
                if !decodes.is_empty() {
                    let decoded = wake.clone();
                    cx.background_executor()
                        .spawn(async move {
                            futures::future::join_all(decodes).await;
                            let _ = decoded.unbounded_send(());
                        })
                        .detach();
                    waiting = Some("its pictures' decoding".to_owned());
                }
            }
            Ok::<_, String>(waiting)
        });
        match waiting {
            Err(message) => break Err(message),
            Ok(Some(_)) if started.elapsed() < wait => {}
            Ok(rest) => break Ok(rest),
        }
    };
    drop((watch, bounds));
    result
}

/// The picture of the pane drawn alone in `any`: a page view's own render, a plugin page with its
/// embeds drawn in, else the pane's rectangle of the window's frame.
async fn picture(client: &gpui::Entity<Client>, any: gpui::AnyWindowHandle, pane: &str, full: bool, cx: &mut gpui::AsyncApp) -> Result<Vec<u8>, String> {
    let page = client.read_with(cx, |c, _| c.solo_leaf().is_some_and(|l| l.kind == "browser" || l.served_page().is_some()));
    let plugin = client.read_with(cx, |c, _| c.plugins.contains_key(pane));
    if page {
        let receive = client.update(cx, |c, _| c.render_native_owned(pane, full));
        return receive.await.unwrap_or_else(|_| Err("the page view did not answer".into()));
    }
    let weak = client.downgrade();
    let pane = pane.to_owned();
    let task = any.update(cx, |_, window, cx| {
        window.spawn(cx, async move |cx| {
            if plugin {
                return super::pane_image::plugin_png(&weak, &pane, cx).await.unwrap_or_else(|| Err("the window closed".into()));
            }
            cx.update(|window, cx| wheel_views::terminal::draw_whole(window, cx)).ok();
            weak.update_in(cx, |c, window, _| c.cut_pane(&pane, window)).unwrap_or_else(|e| Err(e.to_string()))
        })
    }).map_err(|e| e.to_string())?;
    task.await
}

/// The size `pane` last had in any window of `server`'s wheeld.
fn last_size(cx: &App, server: &str, pane: &str) -> Option<(f32, f32)> {
    crate::window_handles().into_iter().find_map(|(_, w)| {
        let clients = std::iter::once(w.shown(cx).ok()?).chain(w.others(cx));
        clients.into_iter().map(|c| c.read(cx)).find(|c| c.server() == server).and_then(|c| c.last_sizes.get(pane).copied())
    })
}

impl Client {
    /// The size `pane` gets from its space's layout in this window.
    fn layout_size(&self, pane: &str) -> (f32, f32) {
        size_in(&self.spaces, pane, self.grid_area(), |tree| self.popped_frames.borrow().remembered(tree))
    }
}

/// The size `pane` of `spaces` gets in a grid `area` big: its grid cell, its card (where
/// `remembered` says a window left it), else the tray's default.
fn size_in(spaces: &[Space], pane: &str, area: Rect, remembered: impl Fn(&Tree) -> Option<Rect>) -> (f32, f32) {
    let Some(space) = spaces.iter().find(|s| s.all().any(|l| l.id == pane)) else { return DEFAULT_SIZE };
    let (mut leaves, mut dividers) = (vec![], vec![]);
    if space.root.holds(pane) {
        crate::layout::place(&space.root, area, &HashMap::new(), &mut leaves, &mut dividers);
    } else if let Some((index, tree)) = space.popped.iter().enumerate().find(|(_, t)| t.holds(pane)) {
        let held = leaves_of(tree).iter().find_map(|l| space.frames.get(&l.id).copied());
        let frame = crate::popped::frame(held.or_else(|| remembered(tree)), index, area.w, area.h);
        let (_, body) = crate::popped::strip_and_body(Rect { x: 0., y: 0., w: frame.w, h: frame.h }, leaves_of(tree).len());
        crate::layout::place(tree, body, &HashMap::new(), &mut leaves, &mut dividers);
    }
    leaves.into_iter().find(|p| p.leaf.id == pane).map_or(DEFAULT_SIZE, |p| (p.rect.w, p.rect.h))
}

/// [`size_in`] for a wheeld no window shows: the grid of any open window, whichever wheeld it shows.
pub fn unshown_size(cx: &App, spaces: &[Space], pane: &str) -> (f32, f32) {
    let area = crate::window_handles().into_iter().find_map(|(_, w)| w.shown(cx).ok().map(|c| c.read(cx).grid_area()));
    area.map_or(DEFAULT_SIZE, |area| size_in(spaces, pane, area, |_| None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shot_waits_for_each_embedded_page_to_load() {
        let keys = vec!["p1#a".to_owned(), "p1#b".to_owned()];
        let panes = serde_json::json!({"p1#a": {"loads": ["A"]}, "p1#b": {"loads": []}});
        assert_eq!(first_unloaded(&keys, &panes), Some("p1#b"), "a page with no finished load is waited for");
        let panes = serde_json::json!({"p1#a": {"loads": ["A"]}});
        assert_eq!(first_unloaded(&keys, &panes), Some("p1#b"), "a page the host has not opened yet is waited for");
        let panes = serde_json::json!({"p1#a": {"loads": ["A"]}, "p1#b": {"loads": ["B"], "loading": true}});
        assert_eq!(first_unloaded(&keys, &panes), Some("p1#b"), "a page loading again is waited for");
        let panes = serde_json::json!({"p1#a": {"loads": ["A"]}, "p1#b": {"loads": ["B"]}});
        assert_eq!(first_unloaded(&keys, &panes), None);
        let panes = serde_json::json!({"p1#a": {"loads": ["A"]}, "p1#b": {"loads": [], "failures": 1}});
        assert_eq!(first_unloaded(&keys, &panes), None, "a page whose load failed is not waited for");
    }
}
