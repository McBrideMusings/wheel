//! Browser and web panes on the phone (ADR-0005). Each pane's page is a WKWebView made by
//! wheel-webkit's `Pages`, the host the Mac app uses too, in a slot view of its own. The slots sit
//! in a container at the bottom of the window, behind the GPUI view, which draws see-through where
//! a page shows: each frame's paint records where every page lies, the slots move there after the
//! frame, and a touch inside one goes through the GPUI view to the page unless GPUI draws a
//! control there (`cover`). A browser page fills the screen under a floating toolbar of back and
//! Home, the URL bar and ⋯, as `apple/iOS/Sources/PhoneBrowser.swift` draws it; a web pane's page
//! lies under the page header.
use crate::app::{Phone, Route, key_pane, plugin_key};
use futures::channel::mpsc::UnboundedReceiver;
use gpui::{AppContext as _, Context, Entity, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px, rgb};
use gpui_component::input::{Input, InputEvent, InputState};
use objc2::{MainThreadMarker, MainThreadOnly as _, msg_send, rc::Retained};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString, NSURL};
use objc2_ui_kit::{UIApplication, UIColor, UIView, UIViewAutoresizing};
use serde_json::json;
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use wheel_gpui_core::{
    layout::Leaf,
    native::{Answer, BrowserEvent, BrowserState, Daemon, Frame},
    pane_menu::Entry,
    racks,
};
use wheel_proto::ClientMsg;
use wheel_webkit::Pages;

/// Racks.Browser.
const BAR: f32 = 48.;
const BUTTON: f32 = 40.;
const GAP: f32 = 8.;
const SIDE: f32 = 12.;
const ICON: f32 = 18.;
const ADDRESS: f32 = 15.;
const FADE: f32 = 24.;
const FADE_OPACITY: f32 = 0.55;

/// What a pane's slot shows: a browser at its home, or an artifact's page.
#[derive(Clone, Debug, PartialEq)]
pub enum Want {
    /// A browser reaches the loopback of wheeld's machine through `daemon`.
    Browser { home: String, daemon: Daemon },
    /// Artifact `name`'s page `page` (a web pane's id, or the page wheeld keeps for a card).
    Artifact { name: String, scope: String, cwd: String, daemon: Daemon, page: String },
}

impl Want {
    /// What `leaf` shows, for a browser or web pane of the space whose directories are `dirs`.
    fn of(leaf: &Leaf, dirs: &HashMap<String, String>, daemon: &Daemon) -> Option<Self> {
        match leaf.kind.as_str() {
            "browser" => Some(Want::Browser { home: leaf.url.clone().unwrap_or_else(|| "about:blank".into()), daemon: daemon.clone() }),
            "web" => Some(Want::Artifact {
                name: leaf.label.clone(),
                scope: leaf.scope.clone().unwrap_or_else(|| "project".into()),
                cwd: dirs.get(&leaf.id).cloned().unwrap_or_default(),
                daemon: daemon.clone(),
                page: leaf.id.clone(),
            }),
            _ => None,
        }
    }

    /// Opening `other` where this is open needs a new view (a browser only takes a new home).
    fn same_view(&self, other: &Want) -> bool {
        matches!((self, other), (Want::Browser { .. }, Want::Browser { .. })) || self == other
    }
}

type Rect = [f64; 4];

fn contains(r: &Rect, x: f64, y: f64) -> bool {
    x >= r[0] && y >= r[1] && x < r[0] + r[2] && y < r[1] + r[3]
}

#[derive(Default)]
struct State {
    pages: Option<Rc<Pages>>,
    container: Option<Retained<UIView>>,
    slots: HashMap<String, Retained<UIView>>,
    /// What each slot shows now, and what the app wants shown after the next apply.
    opened: HashMap<String, Want>,
    wanted: HashMap<String, Want>,
    /// Where this frame's paint laid each page, and the GPUI controls drawn over pages.
    placed: HashMap<String, Rect>,
    covers: Vec<Rect>,
    /// Where each slot was last put, None while hidden.
    applied: HashMap<String, Option<Rect>>,
    /// A sheet lies over the screen: no touch goes to a page.
    blocked: bool,
}

thread_local! {
    // UIKit and WebKit run on the main thread, as GPUI does on iOS.
    static STATE: RefCell<State> = RefCell::default();
}

/// Make the pages' host; its frames (a browser's state, typed text, console lines) come on the receiver.
pub fn start() -> UnboundedReceiver<Frame> {
    let (tx, rx) = futures::channel::mpsc::unbounded();
    let pages = Pages::new(tx, None);
    STATE.with(|s| s.borrow_mut().pages = Some(pages));
    gpui_ios::set_touch_passthrough(passes);
    rx
}

fn pages() -> Option<Rc<Pages>> {
    STATE.with(|s| s.borrow().pages.clone())
}

/// One of a browser's actions (`Pages::browser`), run now: it is called from a handler, never from render.
/// `render_pane` `id` of the page under `key`; false when the phone has no page there.
pub fn render(id: u64, key: &str, full: bool) -> bool {
    let Some(pages) = pages() else { return false };
    let Some(view) = pages.view(key) else { return false };
    pages.render(id, &view, full);
    true
}

/// `inspect_pane` `id` on the page under `key`, answered with a frame (refused when there is none).
pub fn inspect(id: u64, key: &str, action: &str, arg: Option<&str>) -> bool {
    let Some(pages) = pages() else { return false };
    pages.inspect(id, key, action, arg);
    true
}

pub fn browser(key: &str, action: &str, fields: serde_json::Value) {
    if let Some(pages) = pages() {
        pages.browser(key, action, &fields);
    }
}

/// Whether a touch at window point `x`, `y` goes to the page under the GPUI view.
fn passes(x: f32, y: f32) -> bool {
    let (x, y) = (x as f64, y as f64);
    STATE.with(|s| {
        let Ok(s) = s.try_borrow() else { return false };
        !s.blocked && s.placed.values().any(|r| contains(r, x, y)) && !s.covers.iter().any(|r| contains(r, x, y))
    })
}

/// At a frame's start: no page is placed and nothing covers one until this frame's paint says so.
pub fn begin_frame(blocked: bool) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.placed.clear();
        s.covers.clear();
        s.blocked = blocked;
    });
}

/// The pages the app keeps for this frame; the rest close after it.
pub fn want(wanted: HashMap<String, Want>) {
    STATE.with(|s| s.borrow_mut().wanted = wanted);
}

/// The panes whose page is open now.
pub fn opened() -> Vec<String> {
    STATE.with(|s| s.borrow().opened.keys().cloned().collect())
}

fn place(key: &str, bounds: gpui::Bounds<gpui::Pixels>) {
    STATE.with(|s| s.borrow_mut().placed.insert(key.to_owned(), rect(bounds)));
}

fn cover(bounds: gpui::Bounds<gpui::Pixels>) {
    STATE.with(|s| s.borrow_mut().covers.push(rect(bounds)));
}

fn rect(b: gpui::Bounds<gpui::Pixels>) -> Rect {
    [b.origin.x.as_f32() as f64, b.origin.y.as_f32() as f64, b.size.width.as_f32() as f64, b.size.height.as_f32() as f64]
}

/// An element that tells the next apply where its page lies.
fn page_probe(key: String) -> impl gpui::IntoElement {
    gpui::canvas(|_, _, _| (), move |bounds, _, _, _| place(&key, bounds)).absolute().inset_0()
}

/// Where artifact card `id`'s page of `server` lies: the whole of its parent, a sheet's body.
pub(crate) fn card_page(server: usize, id: &str) -> impl gpui::IntoElement {
    page_probe(card_key(server, id))
}

/// An element marking what its parent draws over a page, so a touch there stays with GPUI.
fn cover_probe() -> impl gpui::IntoElement {
    gpui::canvas(|_, _, _| (), move |bounds, _, _, _| cover(bounds)).absolute().inset_0()
}

/// After a frame (`native::apply`): open and close pages as wanted, and move each slot where its
/// page painted, hiding the ones no page painted.
pub fn apply() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(pages) = pages() else { return };
    let Some(container) = container(mtm) else { return };
    let (wanted, opened) = STATE.with(|s| {
        let s = s.borrow();
        (s.wanted.clone(), s.opened.clone())
    });
    for key in opened.keys().filter(|k| !wanted.contains_key(*k)) {
        log::info!("wheel-ios: web page {key} closed");
        pages.close(key);
        if let Some(slot) = STATE.with(|s| s.borrow_mut().slots.remove(key)) {
            slot.removeFromSuperview();
        }
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.opened.remove(key);
            s.applied.remove(key);
        });
    }
    for (key, want) in &wanted {
        let was = opened.get(key);
        if was == Some(want) {
            continue;
        }
        let slot = slot(mtm, &container, key);
        match want {
            Want::Browser { home, .. } if was.is_some_and(|w| w.same_view(want)) => pages.browser(key, "home_is", &json!({"url": home})),
            Want::Browser { home, daemon } => {
                log::info!("wheel-ios: browser page {key} opened");
                pages.open(key, &slot, true, home, true, Some(daemon));
            }
            Want::Artifact { name, scope, cwd, daemon, page } => {
                log::info!("wheel-ios: web page {key} opened on artifact {scope}/{name}");
                pages.open_artifact_page(key, page, &slot, name, scope, cwd, daemon, false);
            }
        }
        // The page follows its slot's size.
        for view in slot.subviews().iter() {
            view.setAutoresizingMask(UIViewAutoresizing::FlexibleWidth | UIViewAutoresizing::FlexibleHeight);
        }
        STATE.with(|s| s.borrow_mut().opened.insert(key.clone(), want.clone()));
    }
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let State { slots, placed, applied, .. } = &mut *s;
        for (key, slot) in slots.iter() {
            let at = placed.get(key).copied();
            if applied.get(key) == Some(&at) {
                continue;
            }
            match at {
                Some(r) => {
                    slot.setFrame(NSRect::new(NSPoint::new(r[0], r[1]), NSSize::new(r[2], r[3])));
                    slot.setHidden(false);
                }
                None => slot.setHidden(true),
            }
            applied.insert(key.clone(), at);
        }
    });
}

/// The view holding every slot, made on first ask at the bottom of the key window: the GPUI view,
/// the root view controller's, draws over it.
fn container(mtm: MainThreadMarker) -> Option<Retained<UIView>> {
    if let Some(c) = STATE.with(|s| s.borrow().container.clone()) {
        return Some(c);
    }
    let app = UIApplication::sharedApplication(mtm);
    // SAFETY: `keyWindow` returns the key UIWindow, a UIView, or nil.
    let window: Option<Retained<UIView>> = unsafe { msg_send![&app, keyWindow] };
    let window = window?;
    let container = UIView::initWithFrame(UIView::alloc(mtm), window.bounds());
    container.setAutoresizingMask(UIViewAutoresizing::FlexibleWidth | UIViewAutoresizing::FlexibleHeight);
    container.setBackgroundColor(Some(&UIColor::clearColor()));
    window.insertSubview_atIndex(&container, 0);
    STATE.with(|s| s.borrow_mut().container = Some(container.clone()));
    Some(container)
}

/// The key of artifact card `id`'s page of `server`, shown in a sheet.
pub fn card_key(server: usize, id: &str) -> String {
    format!("{server}/{CARD}{id}")
}
const CARD: &str = "card:";

fn slot(mtm: MainThreadMarker, container: &UIView, key: &str) -> Retained<UIView> {
    if let Some(slot) = STATE.with(|s| s.borrow().slots.get(key).cloned()) {
        return slot;
    }
    let slot = UIView::initWithFrame(UIView::alloc(mtm), container.bounds());
    slot.setClipsToBounds(true);
    slot.setHidden(true);
    // A card's page sits in a sheet, over what GPUI draws, so it goes on the window above the GPUI
    // view; it takes the touches on it itself and covers only its own frame.
    match container.superview().filter(|_| key_pane(key).starts_with(CARD)) {
        Some(window) => window.addSubview(&slot),
        None => container.addSubview(&slot),
    }
    STATE.with(|s| s.borrow_mut().slots.insert(key.to_owned(), slot.clone()));
    slot
}

/// Hand `url` to whatever on the phone opens it (Safari for a web page).
pub(crate) fn open_outside(url: &str) {
    let (Some(mtm), Some(target)) = (MainThreadMarker::new(), NSURL::URLWithString(&NSString::from_str(url))) else { return };
    // SAFETY: no completion handler, and the options dictionary is empty.
    unsafe { UIApplication::sharedApplication(mtm).openURL_options_completionHandler(&target, &NSDictionary::new(), None) };
}

/// What a browser's address field holds while the person is not typing: the page, nothing on a blank one.
fn resting_address(state: Option<&BrowserState>) -> String {
    state.map(|s| s.address.clone()).filter(|a| a != "about:blank").unwrap_or_default()
}

/// A browser pane's address field and whether it has the keyboard.
pub struct AddressField {
    pub field: Entity<InputState>,
    pub typing: bool,
}

impl Phone {
    /// Keep a page for each browser and web pane of the space on screen and for each opened before
    /// whose pane still exists; a page never shown is not made.
    pub(crate) fn sync_webs(&mut self) {
        let mut wanted = HashMap::new();
        let mut want_space = |server: usize, space_id: &str, only: Option<&[String]>| {
            let Some(remote) = self.remotes.get(server) else { return };
            let Some(space) = remote.space(space_id) else { return };
            let daemon = remote.endpoint.daemon();
            for leaf in space.all() {
                let key = plugin_key(server, &leaf.id);
                if only.is_some_and(|keys| !keys.contains(&key)) {
                    continue;
                }
                if let Some(want) = Want::of(leaf, &space.dirs, &daemon) {
                    wanted.insert(key, want);
                }
            }
        };
        if let Route::Space { server, space, .. } = &self.route {
            want_space(*server, space, None);
        }
        let kept = opened();
        for (server, remote) in self.remotes.iter().enumerate() {
            for space in &remote.layout.spaces {
                want_space(server, &space.id, Some(&kept));
            }
        }
        // An artifact card's page, while its sheet is open.
        if let Some(crate::sheet::Sheet::Artifact { server, id, name, scope, space }) = self.sheet.as_ref().or(self.motion.leaving_sheet())
            && let Some(remote) = self.remotes.get(*server)
        {
            let cwd = space.as_deref().and_then(|s| remote.space(s)).map(|s| s.dir().to_owned()).unwrap_or_default();
            wanted.insert(card_key(*server, id), Want::Artifact { name: name.clone(), scope: scope.clone(), cwd, daemon: remote.endpoint.daemon(), page: id.clone() });
        }
        self.browsers.retain(|k, _| wanted.contains_key(k));
        self.address_fields.retain(|k, _| wanted.contains_key(k));
        want(wanted);
    }

    /// A frame the pages' host sent: a browser's state is kept for its toolbar, typed text goes to
    /// wheeld to read, the page's console goes to wheeld as the phone's.
    pub(crate) fn on_web_frame(&mut self, frame: Frame, cx: &mut Context<Self>) {
        match frame {
            Frame::Event(BrowserEvent::Browser(state)) => {
                self.browsers.insert(state.pane.clone(), state);
                cx.notify();
            }
            Frame::Event(BrowserEvent::Typed { pane: key, text }) => {
                let server = server_of(&key);
                let up = self.remotes.get(server).is_some_and(|r| r.up);
                if !up {
                    browser(&key, "refused", json!({"text": text, "message": "Not connected to wheeld, which says what an address means."}));
                    return;
                }
                let req = self.req();
                self.browser_reqs.insert(req, (key.clone(), text.clone()));
                self.remotes[server].send(&ClientMsg::PaneBrowserOpen { req: Some(req), pane: key_pane(&key).to_owned(), text, on: None });
            }
            Frame::Event(BrowserEvent::Console { pane: key, reset, entries }) => {
                if let Some(remote) = self.remotes.get(server_of(&key)) {
                    remote.send(&ClientMsg::PaneConsole { req: None, pane: key_pane(&key).to_owned(), reset, entries });
                }
            }
            Frame::Event(BrowserEvent::Link { pane, url, .. }) => {
                log::info!("wheel-ios: web page {pane} opens a link outside");
                open_outside(&url);
            }
            Frame::Answer(answer) => {
                let id = match &answer {
                    Answer::Rendered { id, .. } | Answer::Inspected { id, .. } | Answer::Recorded { id, .. } | Answer::Refused { id, .. } => *id,
                };
                let Some(remote) = self.render_asks.remove(&id).and_then(|server| self.remotes.get(server)) else {
                    return log::info!("wheel-ios: web answer {id} has no request to go to");
                };
                match answer {
                    Answer::Rendered { png, .. } => {
                        if let Some(out) = &remote.out {
                            out.put_render(id, None, png);
                        }
                    }
                    Answer::Recorded { movie, frames, millis, .. } => {
                        if let Some(out) = &remote.out {
                            out.put_render(id, Some((frames, millis)), movie);
                        }
                    }
                    Answer::Inspected { text, .. } => remote.send(&ClientMsg::Inspected { id, text }),
                    Answer::Refused { message, .. } => remote.send(&ClientMsg::RenderRefused { id, message }),
                }
            }
            _ => {}
        }
    }

    /// wheeld read typed text as `url`, or as no page with `message`: true when `req` was a browser's.
    pub(crate) fn browser_reply(&mut self, req: u64, url: Option<&str>, message: Option<&str>) -> bool {
        let Some((key, text)) = self.browser_reqs.remove(&req) else { return false };
        match (url, message) {
            (Some(url), _) => browser(&key, "opened", json!({"url": url})),
            (None, message) => browser(&key, "refused", json!({"text": text, "message": message.unwrap_or_default()})),
        }
        true
    }

    /// A web (artifact) pane's page: its page fills it.
    pub(crate) fn web_page(&self, server: usize, leaf: &Leaf) -> gpui::Div {
        div().relative().size_full().child(page_probe(plugin_key(server, &leaf.id)))
    }

    /// A browser pane's page: the page fills the screen, a dark fade under the status bar, and the
    /// toolbar over its foot while it is the one on screen.
    pub(crate) fn browser_page(&mut self, server: usize, leaf: &Leaf, shown: bool, top: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let key = plugin_key(server, &leaf.id);
        let state = self.browsers.get(&key).cloned();
        let mut page = div().relative().size_full().child(page_probe(key.clone()));
        if top > 0. {
            let dark = gpui::hsla(0., 0., 0., FADE_OPACITY);
            let clear = gpui::hsla(0., 0., 0., 0.);
            page = page.child(div().absolute().top_0().left_0().right_0().h(px(top + FADE)).bg(gpui::linear_gradient(180., gpui::linear_color_stop(dark, 0.), gpui::linear_color_stop(clear, 1.))));
        }
        if let Some(failure) = state.as_ref().and_then(|s| s.failure.clone()) {
            page = page.child(
                div().id("browser failure").absolute().inset_0().bg(rgb(racks::BG_PANE)).flex().flex_col().items_center().justify_center().gap(px(10.)).px(px(32.))
                    .child(cover_probe())
                    .child(self.symbol("exclamationmark.triangle", 34., racks::TEXT_SECONDARY))
                    .child(div().text_size(px(20.)).font_weight(gpui::FontWeight::BOLD).text_color(rgb(racks::TEXT_PRIMARY)).child("Could not open the page"))
                    .child(div().text_size(px(15.)).text_color(rgb(racks::TEXT_SECONDARY)).text_center().child(failure.message)),
            );
        }
        if !shown {
            return page;
        }
        let field = self.address_field(&key, window, cx);
        let typing = self.address_fields.get(&key).is_some_and(|f| f.typing);
        let keyboard = crate::space::keyboard_up(window);
        // A keyboard a page field raised takes the toolbar's place; the URL bar's own carries it up.
        if keyboard && !typing {
            return page;
        }
        let bottom = window.safe_area_insets().bottom.as_f32();
        let lift = if keyboard { bottom + GAP } else { bottom.max(GAP) };
        page.child(self.browser_toolbar(server, leaf, &key, state.as_ref(), field, typing, lift, cx))
    }

    /// The URL bar's field for browser `key`, made the first time its toolbar draws.
    fn address_field(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(f) = self.address_fields.get(key) {
            return f.field.clone();
        }
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("Search or enter address"));
        let k = key.to_owned();
        cx.subscribe_in(&field, window, move |this, field, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => {
                let text = field.read(cx).value().trim().to_owned();
                if !text.is_empty() {
                    log::info!("wheel-ios: browser {k}: address submitted");
                    browser(&k, "open", json!({"text": text}));
                }
                window.blur();
                cx.notify();
            }
            InputEvent::Focus => {
                if let Some(f) = this.address_fields.get_mut(&k) {
                    f.typing = true;
                }
                cx.notify();
            }
            InputEvent::Blur => {
                if let Some(f) = this.address_fields.get_mut(&k) {
                    f.typing = false;
                }
                cx.notify();
            }
            _ => {}
        })
        .detach();
        self.address_fields.insert(key.to_owned(), AddressField { field: field.clone(), typing: false });
        field
    }

    #[allow(clippy::too_many_arguments)] // one call site; each is a distinct input of the toolbar
    fn browser_toolbar(&self, server: usize, leaf: &Leaf, key: &str, state: Option<&BrowserState>, field: Entity<InputState>, typing: bool, lift: f32, cx: &mut Context<Self>) -> gpui::Div {
        let floating = |d: gpui::Stateful<gpui::Div>| d.bg(gpui::rgba(racks::FLOATING_CONTROL_RGBA)).border(px(1.)).border_color(rgb(racks::SURFACE_RAISED)).rounded_full();
        let button = |id: &str, symbol: &str, on: bool, action: &'static str| {
            let k = key.to_owned();
            div().id(gpui::ElementId::Name(format!("browser {id}").into())).w(px(BUTTON)).h(px(44.)).flex().items_center().justify_center()
                .child(self.symbol(symbol, ICON, racks::TEXT_PRIMARY))
                .when(!on, |d| d.opacity(0.3))
                .when(on, |d| d.on_click(move |_, _, _| {
                    log::info!("wheel-ios: browser {k}: {action}");
                    browser(&k, action, json!({}));
                }))
        };
        let can_back = state.is_some_and(|s| s.can_go_back);
        let nav = floating(div().id("browser nav")).h(px(BAR)).px(px(4.)).flex().flex_row().items_center()
            .child(button("back", "chevron.backward", can_back, "back"))
            .child(button("home", "house", true, "go_home"));
        let address = resting_address(state);
        // At rest the bar names the site; a tap gives it the whole address and the keyboard.
        let bar = if typing || address.is_empty() {
            floating(div().id("browser address")).flex_1().min_w_0().h(px(BAR)).px(px(SIDE)).flex().items_center().text_size(px(ADDRESS))
                .child(div().flex_1().min_w_0().child(Input::new(&field).appearance(false)))
        } else {
            let shown = wheel_gpui_core::native::site(&address).to_owned();
            floating(div().id("browser address")).flex_1().min_w_0().h(px(BAR)).px(px(SIDE)).flex().items_center().text_size(px(ADDRESS))
                .child(div().truncate().text_color(rgb(racks::TEXT_PRIMARY)).child(shown))
                .on_click(cx.listener(move |_, _, window, cx| {
                    field.update(cx, |s, cx| {
                        s.set_value(address.clone(), window, cx);
                        s.focus(window, cx);
                    });
                }))
        };
        let more = self
            .native_menu(&crate::pane_menu::menu_key(server, &leaf.id), "Browser menu", self.browser_entries(server, leaf, state), true, (BAR, BAR))
            .rounded_full()
            .bg(gpui::rgba(racks::FLOATING_CONTROL_RGBA))
            .border(px(1.))
            .border_color(rgb(racks::SURFACE_RAISED))
            .child(self.symbol("ellipsis", ICON, racks::TEXT_PRIMARY));
        div().absolute().left_0().right_0().bottom(px(lift)).px(px(SIDE)).flex().flex_row().items_center().gap(px(GAP))
            .child(cover_probe())
            .child(nav)
            .child(bar)
            .child(more)
    }

    /// The browser's ⋯: forward, reload and the default browser, then where to go, then the pane's own items.
    fn browser_entries(&self, server: usize, leaf: &Leaf, state: Option<&BrowserState>) -> Vec<Entry> {
        let mut own = vec![
            Entry::action("browser-forward", "Forward", "chevron.forward").enabled(state.is_some_and(|s| s.can_go_forward)),
            Entry::action("browser-reload", "Reload", "arrow.clockwise"),
        ];
        let address = resting_address(state);
        if address.starts_with("http://") || address.starts_with("https://") {
            own.push(Entry::action("browser-outside", "Open in Default Browser", "safari"));
        }
        let back = if self.tray_open.as_deref() == Some(leaf.id.as_str()) { "Back to Backgrounded" } else { "Back to Spaces" };
        let go = vec![
            Entry::action("panes", "Panes", "rectangle.on.rectangle"),
            Entry::action("overview", "Overview", "square.grid.2x2"),
            Entry::action("back", back, "chevron.backward"),
        ];
        let mut entries = vec![Entry::group(own), Entry::group(go)];
        // The pane's own items follow its Panes group, which `go` already holds.
        entries.extend(self.menu_entries(server, leaf).into_iter().skip(1));
        entries
    }

    /// A browser ⋯ item: true when `id` was one.
    pub(crate) fn browser_item(&mut self, server: usize, pane: &str, id: &str, cx: &mut Context<Self>) -> bool {
        let key = plugin_key(server, pane);
        match id {
            "browser-forward" => browser(&key, "forward", json!({})),
            "browser-reload" => browser(&key, "reload", json!({})),
            "browser-outside" => open_outside(&resting_address(self.browsers.get(&key))),
            "back" => {
                if self.tray_open.as_deref() == Some(pane) {
                    self.tray_open = None;
                    self.report_view();
                } else {
                    self.show(Route::Home, cx);
                }
            }
            _ => return false,
        }
        true
    }
}

/// The server index in a page's key (`<server>/<pane>`).
fn server_of(key: &str) -> usize {
    key.split_once('/').and_then(|(s, _)| s.parse().ok()).unwrap_or(0)
}

/// Whether the screen a frame draws leaves pages see-through: a sheet over it takes every touch.
pub fn blocked(phone: &Phone) -> bool {
    phone.sheet.is_some() || phone.overview.is_some() || phone.pair.is_some()
}
