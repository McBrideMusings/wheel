//! A window's native side, spoken to as JSON ops (the debug route and the check send them so). The
//! window's [`Host`] routes the window's keys (`keymap`, `post_key`, `menu_key`), makes a slot view
//! per native pane and per plugin page embed and places, masks and focuses it, and makes what each
//! holds: a browser, a web or artifact page, a map, a video stream. All calls
//! run on the main thread. A browser pane's state, its reports for wheeld and the answers to the
//! daemon requests the view relayed arrive as [`Frame`]s on the window's channel; a picture or
//! movie in an answer stays bytes.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{cell::Cell, ffi::c_void, rc::Rc};
use wheel_proto::{ConsoleEntry, FeedEvent};

/// One picture of a fed pane and what was held on it when it was taken.
pub struct FeedFrame {
    /// Tightly packed BGRA.
    pub bgra: Vec<u8>,
    pub width: usize,
    pub height: usize,
    /// In the picture's pixels; None when the pointer is not over the pane.
    pub pointer: Option<(u32, u32)>,
    pub buttons: Vec<&'static str>,
    pub keys: Vec<String>,
    /// How long the main thread was held to take it.
    pub cost: std::time::Duration,
}

/// A window's native pane host (`appkit::pane_host` in the app crate, which links AppKit): one
/// slot view per native pane in the window's content view, where it sits, what is cut out of it,
/// which view holds the keyboard, and the check's synthetic pointer. Rects are window points from
/// the top left.
pub trait Host {
    /// The slot view of `pane` as an address, made and added to the window on first ask.
    fn slot(&self, pane: &str) -> usize;
    fn place(&self, pane: &str, rect: [f64; 4], hidden: bool, holes: &[[f64; 4]], alpha: f64);
    /// The corner radius of each of `pane`'s holes, in the order `place` gave them (0 for a square one); cuts again when it changed.
    fn hole_radii(&self, pane: &str, radii: &[f64]);
    /// The pane's view takes no click or scroll.
    fn inert(&self, _pane: &str, _inert: bool) {}
    /// Every slot, made now or later, takes no click or scroll.
    fn shield(&self, _on: bool) {}
    /// Round `pane`'s slot itself, as the `clipShape` of the view it stands in for does (0 is square).
    fn corner_radius(&self, pane: &str, radius: f64);
    /// Cut `rect` (a menu's, the preview card's) out of every slot, or close the cut with None.
    fn overlay(&self, rect: Option<[f64; 4]>);
    /// Give the keyboard to `pane`'s content view, else to the GPUI view; whether the window took it.
    fn focus(&self, pane: &str) -> bool;
    /// Remove `pane`'s slot and whatever is in it.
    fn close(&self, pane: &str);
    /// The pane or embed whose slot view is at `address`.
    fn slot_owner(&self, address: usize) -> Option<String>;
    /// Drop every slot and the press monitor: the window is closing.
    fn detach(&self);
    /// Hide every slot, give the keyboard back to the window's view and claim no keys: the window
    /// shows another wheeld's panes.
    fn hide_all(&self);
    /// The chords GPUI's keymap runs now: a key pressed in a native view with one of them moves the
    /// keyboard to the GPUI view before it lands.
    fn keymap(&self, chords: Vec<String>);
    /// The check's key (`post_key`'s `text`, `code` and modifier flags) sent through the window as a
    /// hardware key is; `claimed_by` names the first responder's class when a view took it as a key equivalent.
    fn post_key(&self, value: &Value) -> Value;
    /// The main menu's ⌘`key` item (⇧⌘ with `shift`) sent as AppKit sends it: `sent`, `item`, `target` and `enabled`.
    fn menu_key(&self, key: &str, shift: bool) -> Value;
    /// The window's keyboard and visibility (`root_focused`, `held_slot`, `first_responder`,
    /// `key_window`, `visible`, `app_active`, `native_subviews`), with `panes` empty for [`Native`] to fill.
    fn window_status(&self) -> Value;
    /// A synthesized pointer event sent to the view under `point`, as AppKit routes one; the class of the view it reached.
    fn mouse(&self, mouse: &Mouse) -> Option<String>;
    /// The class of the view under `point` and the pane whose slot holds it.
    fn hit(&self, point: [f64; 2]) -> (Option<String>, Option<String>);
    /// Each slot's facts by pane (`frame_top`, `hidden`, `alpha`, `masked`, `holes`, `mask_rects`) and the overlay's rect.
    fn facts(&self) -> (serde_json::Map<String, Value>, Option<[f64; 4]>);
    /// Show a browser on `url` (`browser`), else a web pane on the plain URL `url`, in `pane`'s
    /// slot. Opening a browser again makes `url` its home; a web pane again on another URL loads it.
    /// `server` is the paired wheeld the pane is on, None for this machine's: its cookies and site
    /// data are kept apart, and a file page names a path this Mac lacks.
    fn open_page(&self, pane: &str, browser: bool, url: &str, server: Option<&str>);
    /// Start the web content process before the first page needs it (a page's first view otherwise waits for the process to launch).
    fn warm_web(&self);
    /// Drop `pane`'s browser or web page, keeping its slot.
    fn close_page(&self, pane: &str);
    /// Show artifact `name` (`scope`) of the space at `cwd` in `pane`'s slot, fetched from `daemon`.
    fn open_artifact(&self, pane: &str, page: &crate::layout::ServedPage, cwd: &str, daemon: &Daemon);
    /// Show `what` in the slot under `key`, a plugin page's embed (`<host pane>#<node>`). Opening the
    /// same kind again keeps the view: a web page loads a new address, an artifact a new page id, and
    /// a map takes the new markers but keeps where it looks.
    fn open_embed(&self, key: &str, what: &Embedded);
    /// One of a browser's actions (see [`Native::browser`]), with its fields in `value`.
    fn browser(&self, pane: &str, action: &str, value: &Value);
    /// `pane_reload` on a browser or web page; false when `pane` holds neither.
    fn reload(&self, pane: &str) -> bool;
    /// `render_pane` `id` when `pane`'s slot holds a WKWebView, answered with a frame; false when it holds none.
    fn render(&self, id: u64, pane: &str, full: bool) -> bool;
    /// Start picturing browser or web pane `pane` for a live feed (ADR-0083): its page is kept
    /// drawing until [`Host::feed_end`]. The error says why it cannot be fed.
    fn feed_begin(&self, _pane: &str) -> Result<(), String> {
        Err("this client cannot send a feed of a pane".into())
    }
    /// One picture of a fed pane, handed to `done` once the page has drawn it.
    fn feed_frame(&self, _pane: &str, done: Box<dyn FnOnce(Result<FeedFrame, String>)>) {
        done(Err("this client cannot send a feed of a pane".into()))
    }
    /// Apply a feed's clicks and keys to a fed pane's page, moving no focus.
    fn feed_input(&self, _pane: &str, _events: &[FeedEvent]) -> Result<(), String> {
        Err("this client cannot send a feed of a pane".into())
    }
    /// The feed of `pane` is over: let go of every key and button it holds, and of the page.
    fn feed_end(&self, _pane: &str) {}
    /// Count `pane`'s web view visible for `seconds`, as a recording does, for a check of the hidden
    /// app; false when the slot holds none.
    fn hold(&self, pane: &str, seconds: f64) -> bool;
    /// The pictures of plugin pane `pane`'s shown embed slots (`<pane>#<node>`: a web page, a map, a
    /// video stream), handed to `done` once every one is drawn; a slot that drew nothing is left out.
    fn embed_pictures(&self, pane: &str, done: Box<dyn FnOnce(Vec<EmbedPicture>)>);
    /// `inspect_pane` `id` on a browser's page, answered with a frame.
    fn inspect(&self, id: u64, pane: &str, action: &str, arg: Option<&str>);
    /// The check's snapshot of every shown WKWebView, each written to `<directory>/<pane>-web.png`, and
    /// of every shown map to `<directory>/<key>-map.png` (a `/` in an embed's key written as `_`).
    fn snapshot(&self, directory: &str);
    /// Each page's status entry by pane (`kind`, `url`, `loads` and the rest), and the window's own
    /// (`snapshots_pending`, `snapshots_waiting`, `logs`, `errors`).
    fn pages(&self) -> (serde_json::Map<String, Value>, Value);
    /// A check's stand-in for a person's input on the video stream in embed `key`'s slot, handed to
    /// the stream view's own handlers; false when the slot holds no stream taking input.
    fn stream_touch(&self, key: &str, touch: &StreamTouch) -> bool;
    /// The pane holding the keyboard in this window (None while the window is not the focused one):
    /// game controllers drive only the video stream in that pane.
    fn stream_focus(&self, pane: Option<&str>);
}

/// One embed slot's picture for a plugin pane's `pane shot`: where the slot lies and the parts of it
/// not cut out (window points from the top left), and its pixels.
pub struct EmbedPicture {
    pub frame: [f64; 4],
    pub visible: Vec<[f64; 4]>,
    pub source: PictureSource,
    /// The slot's corner radius, in points.
    pub radius: f64,
    /// The picture covers the slot, cropped, instead of fitting inside it (a stream's `fit = "cover"`).
    pub cover: bool,
}

/// Makes a slot's pixels when called: a decode or a video frame's conversion, so call it off the main thread.
pub type PictureSource = Box<dyn FnOnce() -> Option<Pixels> + Send>;

/// Tightly packed RGBA pixels.
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// What a check does on a `VideoStream` with no real input (the pane host's `stream_key` and `stream_click`).
#[derive(Clone, Debug, PartialEq)]
pub enum StreamTouch {
    /// A key down and a key up typing `characters`, key code 0 and no modifiers.
    Type(String),
    /// A left press and release at the view's middle.
    Click,
}

/// What a plugin page's `WebView`, `Map`, `Video` or `VideoStream` shows in a slot of its own (wheel-4d1o.5, wheel-4d1o.6).
#[derive(Clone, Debug, PartialEq)]
pub enum Embedded {
    /// An http or https address in a WKWebView with `server`'s data store (`Daemon::server`). It
    /// navigates only to http, https and about, and a link asking for a new window opens in place.
    Web { url: String, server: Option<String> },
    /// Artifact `name` (`scope` project or machine) as wheeld's page `id` at `/artifacts/<id>/`,
    /// fetched from `daemon`, in the store of that artifact in the space at `cwd`. `fits`: the
    /// embed is as tall as its document (`height = "content"`), so a scroll over it scrolls the page around it.
    Artifact { id: String, name: String, scope: String, cwd: String, daemon: Daemon, fits: bool },
    /// An MKMapView on the region around `latitude`, `longitude`, `span` degrees across both ways,
    /// with a titled pin per marker: (title, latitude, longitude).
    Map { latitude: f64, longitude: f64, span: f64, markers: Vec<(String, f64, f64)> },
    /// A plugin backend's video stream `stream` (`<plugin>.<name>`, ADR-0053), read from the unix
    /// socket `socket` once wheeld has named one. `error` is wheeld's refusal or why the last
    /// connection ended, shown over the picture; `input` sends the keys, pointer and controllers on
    /// it to the backend; `fills` crops the picture to fill the slot; `gain` is the audio's, 0 to 1.
    /// `relay` is set when wheeld runs on another machine, whose socket this one cannot open.
    Stream { stream: String, socket: Option<String>, error: Option<String>, input: bool, fills: bool, gain: f32, relay: Option<Relay> },
    /// A video: `url` is an http or https address, or with `media` the path of a file on that
    /// wheeld's machine. `controls` draws the player's own controls over the picture; `playing`
    /// plays or pauses it and `seek` moves it to that second, each when its value changes (None
    /// leaves it to the person); `gain` is the audio's, 0 to 1.
    Video { url: String, media: Option<Daemon>, controls: bool, playing: Option<bool>, seek: Option<f64>, gain: f32 },
    /// A Files pane's file in Quick Look: `path` is a file on this Mac (a remote file's cached
    /// copy), and a new `version` shows it again.
    QuickLook { path: String, version: Option<String> },
}

/// A wheeld a file or an artifact's page is read from: its `/ws` URL, the token it takes and the
/// certificate pinned for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Daemon {
    pub ws: String,
    pub token: String,
    pub pin: Option<String>,
    /// The id this app keeps a paired wheeld under; None for the local one. Its web pages keep
    /// their storage apart by it.
    pub server: Option<String>,
}

impl Daemon {
    /// The wheeld whose socket is at `ws` (its token in the query), trusted by `pin`.
    pub fn of(ws: &str, pin: Option<&str>, server: Option<&str>) -> Self {
        let token = crate::artifact_page::daemon_of(ws).map(|(_, t)| t).unwrap_or_default();
        Daemon { ws: ws.to_owned(), token, pin: pin.map(str::to_owned), server: server.map(str::to_owned) }
    }

    /// `GET /file` there. Blocks until answered.
    pub fn fetch(&self, ask: &wheel_proto::fetch::Ask) -> Result<wheel_proto::fetch::Reply, String> {
        crate::daemon::fetch(&self.ws, self.pin.as_deref(), &self.token, ask)
    }

    /// A web page's request sent there, its reply handed to `on` as it arrives; blocks until it ends or `stopped` fires.
    pub fn send(&self, request: wheel_proto::fetch::PageRequest, stopped: &wheel_proto::fetch::Stopped, on: impl FnMut(wheel_proto::fetch::Streamed)) -> Result<(), String> {
        crate::daemon::send(&self.ws, self.pin.as_deref(), &self.token, request, stopped, on)
    }
}

/// wheeld's `/stream` WebSocket carrying a stream socket's bytes both ways, for a wheeld on another
/// machine: `url` holds the pane, the stream and the token; `pin` is the certificate pinned for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Relay {
    pub url: String,
    pub pin: Option<String>,
}

impl Relay {
    /// The relay for stream `stream` of pane `pane` on the wheeld whose `/ws` URL is `ws`.
    pub fn new(ws: &str, pin: Option<String>, pane: &str, stream: &str) -> Self {
        let (base, query) = ws.split_once('?').unwrap_or((ws, ""));
        let base = base.strip_suffix("/ws").unwrap_or(base);
        let mut url = format!("{base}/stream?pane={}&stream={}", escape(pane), escape(stream));
        if !query.is_empty() {
            url = format!("{url}&{query}");
        }
        Self { url, pin }
    }
}

/// `s` as a URL query value.
fn escape(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod relay_tests {
    use super::Relay;

    #[test]
    fn a_relay_url_keeps_the_token_and_names_the_pane_and_stream() {
        let r = Relay::new("wss://agent.example:7171/ws?token=abc", None, "p235", "moonlight.main");
        assert_eq!(r.url, "wss://agent.example:7171/stream?pane=p235&stream=moonlight.main&token=abc");
        assert_eq!(Relay::new("ws://h/ws", None, "p 1", "a&b").url, "ws://h/stream?pane=p%201&stream=a%26b");
    }
}

/// One synthesized pointer event (the check's and the debug route's `post_mouse`). A context menu
/// is asked for with `control` on a left press, as a Mac control-click asks for one.
#[derive(Debug, Clone, Deserialize)]
pub struct Mouse {
    pub kind: MouseKind,
    pub point: [f64; 2],
    #[serde(default)]
    pub control: bool,
    #[serde(default)]
    pub command: bool,
    #[serde(default = "one")]
    pub clicks: i64,
}
fn one() -> i64 {
    1
}
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseKind {
    Down,
    Drag,
    Move,
    Up,
}

/// The native views of one window: its pane host, set once the window has its content view.
pub struct Native {
    /// The window's content view `set_host` was given (null before): where AppKit places the window.
    ns_view: Cell<usize>,
    host: std::cell::RefCell<Option<Rc<dyn Host>>>,
    /// The window shows another client: nothing is placed, focused or claimed until `unpark`.
    parked: Cell<bool>,
    /// The panes are darkened: no slot takes a click or the keyboard.
    frozen: Cell<bool>,
    covered: std::cell::RefCell<Vec<String>>,
}
impl Native {
    pub fn new() -> Rc<Self> {
        Rc::new(Self { ns_view: Cell::new(0), host: std::cell::RefCell::new(None), parked: Cell::new(false), frozen: Cell::new(false), covered: std::cell::RefCell::default() })
    }
    /// The window's pane host, given once its content view `ns_view` exists.
    pub fn set_host(&self, host: Rc<dyn Host>, ns_view: *mut c_void) {
        *self.host.borrow_mut() = Some(host);
        self.ns_view.set(ns_view as usize);
    }
    fn host(&self) -> Option<Rc<dyn Host>> {
        self.host.borrow().clone()
    }
    fn slot(&self, pane: &str) -> usize {
        self.host().map_or(0, |h| h.slot(pane))
    }
    /// The window's content view, null before `set_host` and after `detach`.
    pub fn ns_view(&self) -> *mut c_void {
        self.ns_view.get() as *mut c_void
    }
    /// The window is closing: the host drops its views and monitors.
    pub fn detach(&self) {
        if let Some(host) = self.host.borrow_mut().take() {
            host.detach();
        }
        self.ns_view.set(0);
    }
    /// One op by its JSON, run by the window's host; `status` and any op it does not name answer
    /// with the window's status. The debug route and the check send ops this way.
    pub fn call(&self, value: Value) -> Value {
        let host = self.host();
        let rect = |v: &Value| serde_json::from_value::<[f64; 4]>(v.clone()).ok();
        match (value["op"].as_str(), &host) {
            (Some("place"), Some(_)) => {
                let holes: Vec<[f64; 4]> = serde_json::from_value(value["holes"].clone()).unwrap_or_default();
                if let Some(r) = rect(&value["rect"]) {
                    self.place(value["pane"].as_str().unwrap_or_default(), r, value["hidden"] == true, &holes, value["alpha"].as_f64().unwrap_or(1.));
                }
                self.status()
            }
            (Some("overlay"), Some(h)) => {
                h.overlay(if value["open"] == true { rect(&value["rect"]) } else { None });
                self.status()
            }
            (Some("focus"), Some(h)) => json!({"accepted": h.focus(value["pane"].as_str().unwrap_or_default())}),
            (Some("post_mouse"), Some(h)) => match serde_json::from_value::<Mouse>(value.clone()) {
                Ok(m) => json!({"target": h.mouse(&m).unwrap_or_else(|| "nil".into())}),
                Err(e) => json!({"error": e.to_string()}),
            },
            (Some("hit"), Some(h)) => {
                let point: [f64; 2] = serde_json::from_value(value["point"].clone()).unwrap_or_default();
                let (class, pane) = h.hit(point);
                json!({"class": class.unwrap_or_else(|| "nil".into()), "pane": pane})
            }
            (Some("open"), Some(h)) => {
                let pane = value["pane"].as_str().unwrap_or_default();
                let browser = value["kind"] == "browser";
                if browser || (value["kind"] == "web" && value["artifact"].is_null()) {
                    h.open_page(pane, browser, value["url"].as_str().unwrap_or(if browser { "about:blank" } else { "" }), value["server"].as_str());
                    return self.status();
                }
                if value["kind"] == "web" {
                    let text = |k: &str| value[k].as_str().unwrap_or_default().to_owned();
                    let page = crate::layout::ServedPage { name: text("artifact"), scope: text("scope"), path: text("path") };
                    h.open_artifact(pane, &page, &text("cwd"), &Daemon::of(&text("ws"), value["pin"].as_str(), value["server"].as_str()));
                    return self.status();
                }
                h.close_page(pane);
                self.status()
            }
            (Some("close"), Some(h)) => {
                h.close_page(value["pane"].as_str().unwrap_or_default());
                self.status()
            }
            (Some("browser"), Some(h)) => {
                h.browser(value["pane"].as_str().unwrap_or_default(), value["action"].as_str().unwrap_or_default(), &value);
                self.status()
            }
            (Some("reload"), Some(h)) => {
                h.reload(value["pane"].as_str().unwrap_or_default());
                self.status()
            }
            (Some("inspect"), Some(h)) => {
                h.inspect(value["id"].as_u64().unwrap_or_default(), value["pane"].as_str().unwrap_or_default(), value["action"].as_str().unwrap_or_default(), value["arg"].as_str());
                self.status()
            }
            (Some("snapshot"), Some(h)) => {
                h.snapshot(value["directory"].as_str().unwrap_or_default());
                self.status()
            }
            (Some("keymap"), Some(h)) => {
                h.keymap(serde_json::from_value(value["chords"].clone()).unwrap_or_default());
                self.status()
            }
            (Some("post_key"), Some(h)) => h.post_key(&value),
            (Some("menu_key"), Some(h)) => h.menu_key(value["key"].as_str().unwrap_or_default(), value["shift"] == true),
            (_, Some(h)) => self.with_facts(h.window_status()),
            (_, None) => json!({}),
        }
    }
    /// The window's status with the host's pages and each pane's slot facts and the overlay folded in, where it lists panes,
    /// and the pane whose slot held the keyboard before the last routed key as `held_before_key`.
    fn with_facts(&self, mut reply: Value) -> Value {
        let Some(host) = self.host() else { return reply };
        if let Some(address) = reply.get("held_slot").and_then(Value::as_u64) {
            reply["held_before_key"] = json!(host.slot_owner(address as usize).unwrap_or_default());
        }
        if let Some(panes) = reply.get_mut("panes").and_then(Value::as_object_mut) {
            let (pages, own) = host.pages();
            panes.extend(pages);
            let (facts, overlay) = host.facts();
            for (pane, entry) in panes.iter_mut() {
                if let (Some(into), Some(Value::Object(from))) = (entry.as_object_mut(), facts.get(pane)) {
                    into.extend(from.clone());
                }
            }
            reply["overlay"] = json!(overlay);
            for key in ["snapshots_pending", "snapshots_waiting"] {
                reply[key] = own[key].clone();
            }
            for key in ["logs", "errors"] {
                let mine = own[key].as_array().cloned().unwrap_or_default();
                match reply[key].as_array_mut() {
                    Some(list) => list.extend(mine),
                    None => reply[key] = Value::Array(mine),
                }
            }
        }
        reply
    }
    pub fn status(&self) -> Value {
        self.call(json!({"op":"status"}))
    }
    /// Show the page at `url` in a WKWebView for `pane`; opening it again with a new URL navigates.
    pub fn open_web(&self, pane: &str, url: &str) {
        self.call(json!({"op":"open","pane":pane,"kind":"web","url":url,"slot":self.slot(pane)}));
    }
    /// Show the page wheeld serves for `pane`, an artifact's or a plugin's: its page in a WKWebView under the client's own `wheel-page` scheme, fetched from `daemon` and kept in the store of the
    /// artifact in the space at `cwd`.
    pub fn open_artifact(&self, pane: &str, page: &crate::layout::ServedPage, space: Option<&str>, cwd: &str, daemon: &Daemon) {
        self.call(json!({"op":"open","pane":pane,"kind":"web","artifact":page.name,"scope":page.scope,"path":page.path,"space":space,"cwd":cwd,"ws":daemon.ws,"pin":daemon.pin,"server":daemon.server,"slot":self.slot(pane)}));
    }
    /// Start the web content process now, so the first browser or web pane a space shows does not wait for it. Asking again does nothing.
    pub fn warm_web(&self) {
        if let Some(h) = self.host() {
            h.warm_web();
        }
    }
    /// Show a browser pane on `url` (ADR-0005), made by the window's host. `server` is the paired
    /// wheeld the pane is on, None for this machine's: its cookies and site data are kept apart,
    /// and a file page names a path this Mac does not have. Opening it again makes `url` the
    /// pane's home.
    pub fn open_browser(&self, pane: &str, url: &str, server: Option<&str>) {
        self.call(json!({"op":"open","pane":pane,"kind":"browser","url":url,"server":server,"slot":self.slot(pane)}));
    }
    /// One of a browser pane's actions: `back`, `forward`, `reload`, `stop`, `clear_failure`,
    /// `go_home`, `open` (with `text`), `opened` and `home_is` (with `url`), `refused` (with `text` and
    /// `message`).
    pub fn browser(&self, pane: &str, action: &str, fields: Value) {
        let mut value = json!({"op":"browser","pane":pane,"action":action});
        if let (Some(into), Some(from)) = (value.as_object_mut(), fields.as_object()) {
            into.extend(from.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        self.call(value);
    }
    /// wheeld's `render_pane` `id` of a pane whose slot holds a WKWebView, answered through a frame;
    /// false when it holds none.
    pub fn render(&self, id: u64, pane: &str, full: bool) -> bool {
        self.host().is_some_and(|h| h.render(id, pane, full))
    }
    pub fn feed_begin(&self, pane: &str) -> Result<(), String> {
        self.host().ok_or("this window has no pages")?.feed_begin(pane)
    }
    pub fn feed_frame(&self, pane: &str, done: Box<dyn FnOnce(Result<FeedFrame, String>)>) {
        match self.host() {
            Some(h) => h.feed_frame(pane, done),
            None => done(Err("this window has no pages".into())),
        }
    }
    pub fn feed_input(&self, pane: &str, events: &[FeedEvent]) -> Result<(), String> {
        self.host().ok_or("this window has no pages")?.feed_input(pane, events)
    }
    pub fn feed_end(&self, pane: &str) {
        if let Some(h) = self.host() {
            h.feed_end(pane);
        }
    }
    /// [`Host::hold`]; false without a host.
    pub fn hold(&self, pane: &str, seconds: f64) -> bool {
        self.host().is_some_and(|h| h.hold(pane, seconds))
    }
    /// Plugin pane `pane`'s embed slot pictures ([`Host::embed_pictures`]); none without a host.
    pub fn embed_pictures(&self, pane: &str, done: Box<dyn FnOnce(Vec<EmbedPicture>)>) {
        match self.host() {
            Some(h) => h.embed_pictures(pane, done),
            None => done(vec![]),
        }
    }
    /// wheeld's `inspect_pane` `id`: the host runs `action` on `pane`'s browser page (or, for `open`, sends the browser to the page `arg`) and answers through a frame.
    pub fn inspect(&self, id: u64, pane: &str, action: &str, arg: Option<&str>) {
        self.call(json!({"op":"inspect","id":id,"pane":pane,"action":action,"arg":arg}));
    }
    /// `pane_reload`: open `pane`'s artifact page again or reload its browser's page.
    pub fn reload(&self, pane: &str) {
        self.call(json!({"op":"reload","pane":pane}));
    }
    /// Put `pane`'s view on `rect` (x, y, w, h in window points, top-left origin), with `holes`
    /// (the same coordinates) cut out of it: the cards drawn over it. `alpha` is how opaque it draws.
    pub fn place(&self, pane: &str, rect: [f64; 4], hidden: bool, holes: &[[f64; 4]], alpha: f64) {
        if let Some(host) = self.host() {
            host.place(pane, rect, hidden || self.parked.get(), holes, alpha);
            // A plugin pane's embed slots are named `<pane>#…`.
            let covered = self.covered.borrow().iter().any(|c| Some(c.as_str()) == pane.split('#').next());
            host.inert(pane, self.frozen.get() || covered);
        }
    }
    pub fn corner_radius(&self, pane: &str, radius: f64) {
        if let Some(host) = self.host() {
            host.corner_radius(pane, radius);
        }
    }
    /// The slots `ids` lie under a card: they take no clicks from their next placement on.
    pub fn cover(&self, ids: &[String]) {
        *self.covered.borrow_mut() = ids.to_vec();
    }
    /// Slot `id` lies under the card too.
    pub fn cover_also(&self, id: &str) {
        self.covered.borrow_mut().push(id.to_owned());
    }
    /// A popover is open over the window: no native view takes a press until it closes.
    pub fn shield(&self, on: bool) {
        if let Some(host) = self.host() {
            host.shield(on);
        }
    }
    /// Every slot placed from now on takes no click, and `focus` gives the keyboard to the GPUI view.
    pub fn freeze(&self, frozen: bool) {
        self.frozen.set(frozen);
    }
    /// Round `pane`'s holes: `radii` by hole, in the order `place` takes them.
    pub fn hole_radii(&self, pane: &str, radii: &[f64]) {
        if let Some(host) = self.host() {
            host.hole_radii(pane, radii);
        }
    }
    /// Cut `rect` (a menu's, the preview card's; window points from the top left) out of every native
    /// pane and give the keyboard to the GPUI view, or close the cut with None.
    pub fn overlay(&self, rect: Option<[f64; 4]>) {
        if let Some(host) = self.host().filter(|_| !self.parked.get()) {
            host.overlay(rect);
        }
    }
    /// Give `pane`'s native view the keyboard; a pane with none (GPUI draws it) gives it to the GPUI view.
    pub fn focus(&self, pane: &str) {
        if let Some(host) = self.host().filter(|_| !self.parked.get()) {
            host.focus(if self.frozen.get() { "" } else { pane });
        }
    }
    pub fn park(&self) {
        self.parked.set(true);
        if let Some(host) = self.host() {
            host.hide_all();
        }
    }
    pub fn unpark(&self) {
        self.parked.set(false);
    }
    pub fn close(&self, pane: &str) {
        if let Some(host) = self.host() {
            host.close(pane);
        }
    }
    /// Show `what` in embed `key`'s own slot, made on first ask; the pane host never sees it.
    pub fn open_embed(&self, key: &str, what: &Embedded) {
        if let Some(host) = self.host() {
            host.open_embed(key, what);
        }
    }
    /// Remove embed `key`'s slot and its view.
    pub fn close_embed(&self, key: &str) {
        if let Some(host) = self.host() {
            host.close(key);
        }
    }
    /// `pane_reload` of the artifact page embed `key` shows.
    pub fn reload_embed(&self, key: &str) {
        if let Some(host) = self.host() {
            host.reload(key);
        }
    }
    /// Tell the video streams which pane holds the keyboard ([`Host::stream_focus`]).
    pub fn stream_focus(&self, pane: Option<&str>) {
        if let Some(host) = self.host() {
            host.stream_focus(pane);
        }
    }
    /// A check's input on the stream in embed `key`'s slot ([`Host::stream_touch`]).
    pub fn stream_touch(&self, key: &str, touch: &StreamTouch) -> bool {
        self.host().is_some_and(|h| h.stream_touch(key, touch))
    }
    /// Embed `key`'s slot facts (`frame_top`, `hidden`, `holes`, a map's `map`) with its page's
    /// status entry (`url`, `loads`, `store`, `page`) folded in; null when it has no slot.
    pub fn embed_facts(&self, key: &str) -> Value {
        let Some(host) = self.host() else { return Value::Null };
        let (mut facts, _) = host.facts();
        let Some(mut entry) = facts.remove(key) else { return Value::Null };
        if let (Some(into), Some(Value::Object(page))) = (entry.as_object_mut(), host.pages().0.remove(key)) {
            into.extend(page);
        }
        entry
    }
}

/// A browser pane's chrome state, as the host last sent it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct BrowserState {
    pub pane: String,
    /// The page the view is on, or the one the daemon gave it before anything committed.
    pub url: String,
    /// What the address field shows: the failed address while a failure shows, else the page.
    pub address: String,
    pub title: String,
    pub loading: bool,
    pub progress: f64,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub failure: Option<Failure>,
}

/// What a phone's URL bar shows at rest: the page's site, or its whole address when it names no
/// host (`about:blank`, a file).
pub fn site(address: &str) -> &str {
    let Some((_, rest)) = address.split_once("://") else { return address };
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    if host.is_empty() { address } else { host }
}

/// The last load that failed, shown over the page until the next one starts.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Failure {
    pub address: String,
    pub message: String,
}

/// What the host or the pane host says on its own: a browser pane's state (`browser`), its reports
/// for wheeld (`typed`, `console`), or the answer to a daemon request the view relayed.
#[derive(Debug)]
pub enum Frame {
    Event(BrowserEvent),
    Answer(Answer),
}
impl Frame {
    /// The event the host wrote as JSON (`{"event": "browser", …}`).
    pub fn event(value: Value) -> Result<Self, String> {
        serde_json::from_value(value).map(Frame::Event).map_err(|e| e.to_string())
    }
}
#[derive(Debug, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum BrowserEvent {
    Browser(BrowserState),
    /// The person submitted `text` in the address field: wheeld says what page it means (`pane_browser_open`).
    Typed { pane: String, text: String },
    /// The page wrote to its console (`pane_console`); `reset` says it just loaded.
    Console { pane: String, reset: bool, entries: Vec<ConsoleEntry> },
    /// A press landed in `pane`'s native view at `point` (the window's top-left coordinates),
    /// where the GPUI view never sees it.
    Pressed { pane: String, point: [f32; 2] },
    /// The connection of video stream embed `pane` to `socket` ended, `why` in the words its note
    /// shows; `shown` says it showed a picture first.
    StreamEnded { pane: String, socket: String, why: String, #[serde(default)] shown: bool },
    /// A link in `pane`'s page leaves it: a new window, a click outside an artifact's folder, or
    /// a click with a key held. The view decides where `url` opens (`links.open`).
    Link { pane: String, url: String, #[serde(default)] keys: crate::chat_links::Held },
    /// Embedded artifact `pane`'s document is `height` points tall (WheelUI's `EmbedSize`).
    EmbedSize { pane: String, height: f32 },
    /// `pane`'s page finished loading.
    Loaded { pane: String },
    /// Video embed `pane` is at `time` of `duration` seconds (None until it is known) and is
    /// `playing` or not: raised when it is ready, about 4 times a second while it plays, and when
    /// it starts, stops or jumps.
    Playback { pane: String, time: f64, duration: Option<f64>, playing: bool },
    /// `pane`'s native view started or stopped making sound.
    Audio { pane: String, playing: bool },
}
/// The answer to `render_pane` or `inspect_pane` `id`: a PNG or a movie, as bytes.
#[derive(Debug)]
pub enum Answer {
    Rendered { id: u64, png: Vec<u8> },
    Inspected { id: u64, text: String },
    Recorded { id: u64, movie: Vec<u8>, frames: u64, millis: u64 },
    Refused { id: u64, message: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_url_bar_names_the_site_or_the_whole_address() {
        assert_eq!(site("https://example.com/a/b?c"), "example.com");
        assert_eq!(site("http://user@host:8080/x"), "host:8080");
        assert_eq!(site("about:blank"), "about:blank");
        assert_eq!(site("file:///Users/me/a.html"), "file:///Users/me/a.html");
    }

    #[test]
    fn events_read_from_the_hosts_json() {
        let state = Frame::event(serde_json::from_str(r#"{"event":"browser","pane":"p3","url":"about:blank","address":"about:blank","title":"","loading":false,"progress":0,"can_go_back":false,"can_go_forward":false}"#).unwrap()).unwrap();
        assert!(matches!(state, Frame::Event(BrowserEvent::Browser(BrowserState { ref pane, ref failure, .. })) if pane == "p3" && failure.is_none()));
        let typed = Frame::event(serde_json::from_str(r#"{"event":"typed","pane":"p3","text":"example.com"}"#).unwrap()).unwrap();
        assert!(matches!(typed, Frame::Event(BrowserEvent::Typed { ref text, .. }) if text == "example.com"));
        let console = Frame::event(serde_json::from_str(r#"{"event":"console","pane":"p3","reset":true,"entries":[{"time":5,"level":"log","text":"hi"}]}"#).unwrap()).unwrap();
        assert!(matches!(console, Frame::Event(BrowserEvent::Console { reset: true, ref entries, .. }) if entries.len() == 1 && entries[0].text == "hi"));
        let pressed = Frame::event(serde_json::from_str(r#"{"event":"pressed","pane":"p4","point":[12.5,40]}"#).unwrap()).unwrap();
        assert!(matches!(pressed, Frame::Event(BrowserEvent::Pressed { ref pane, point: [12.5, 40.] }) if pane == "p4"));
        let ended = Frame::event(serde_json::from_str(r#"{"event":"stream_ended","pane":"p4#n7","socket":"/tmp/s/demo.sock","why":"The stream ended"}"#).unwrap()).unwrap();
        assert!(matches!(ended, Frame::Event(BrowserEvent::StreamEnded { ref pane, ref why, .. }) if pane == "p4#n7" && why == "The stream ended"));
        let loaded = Frame::event(serde_json::from_str(r#"{"event":"loaded","pane":"p5"}"#).unwrap()).unwrap();
        assert!(matches!(loaded, Frame::Event(BrowserEvent::Loaded { ref pane }) if pane == "p5"));
        let audio = Frame::event(serde_json::from_str(r#"{"event":"audio","pane":"p5#n2","playing":true}"#).unwrap()).unwrap();
        assert!(matches!(audio, Frame::Event(BrowserEvent::Audio { ref pane, playing: true }) if pane == "p5#n2"));
        assert!(Frame::event(serde_json::json!({"answer": "refused", "id": 8, "message": "not shown"})).is_err(), "an answer is never JSON");
    }
}
