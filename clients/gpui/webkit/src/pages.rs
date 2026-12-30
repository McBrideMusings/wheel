//! Browser panes, plain web panes (a URL) and artifact pages as WKWebViews made here and put in
//! the pane host's slots (wheel-kq6t.2, wheel-kq6t.3, ADR-0056). An artifact's page opens under the
//! `wheel-page` scheme `page_scheme` answers, in its own website data store (ADR-0048). A browser is an ordinary browser on any http,
//! https or file page, with the default website data store, so a login survives a relaunch; its
//! chrome state, typed text and console go to the GPUI view as frames on the window's channel.
//! Every WKWebView in a slot (an artifact page's too) is drawn here for `render_pane` and the
//! check's snapshots; `inspect_pane` runs in a browser's page. A browser handed wheeld's
//! connection (the phone's) loads a page on wheeld's machine's loopback through it, under
//! `wheel-loopback` (ADR-0005), and shows and reports it by the address that machine has.
use crate::{
    Capture, Film, Hold, cookie_jar, main_thread,
    page_scheme::PageScheme,
    platform::{self, GpuWatch, Image, Slot, WKWebView},
};
#[cfg(target_os = "macos")]
use crate::popup::{self, Popup};
#[cfg(target_os = "ios")]
use crate::platform::MessageView as _;
use block2::{DynBlock, RcBlock};
use futures::channel::mpsc::UnboundedSender;
use objc2::{
    DefinedClass, MainThreadOnly, Message as _, define_class, msg_send, sel,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSHTTPURLResponse, NSJSONSerialization, NSJSONWritingOptions, NSKeyValueChangeKey,
    NSKeyValueObservingOptions, NSNumber, NSObjectNSKeyValueObserverRegistration, NSPoint, NSRect, NSSize, NSString, NSURL, NSURLRequest, NSUUID,
};
#[cfg(target_os = "macos")]
use objc2_web_kit::WKOpenPanelParameters;
#[cfg(target_os = "macos")]
use objc2_foundation::NSOperationQueue;
use objc2_web_kit::{
        WKBackForwardListItem, WKContentWorld, WKFrameInfo, WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationResponse,
    WKNavigationResponsePolicy, WKNavigationType, WKScriptMessage, WKScriptMessageHandler, WKSnapshotConfiguration, WKUIDelegate,
    WKUserContentController, WKUserScript, WKUserScriptInjectionTime, WKWebViewConfiguration, WKWebsiteDataStore, WKWindowFeatures,
};
use wheel_gpui_core::native::{Answer, Daemon, Frame};
use wheel_gpui_core::{artifact_page, chat_links::Held, layout::ServedPage, loopback, page_load::PageLoad};
use serde_json::{Map, Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    ffi::c_void,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

/// The name the console script posts to (`BrowserConsole.handlerName`).
const CONSOLE: &str = "wheelConsole";
/// The name an embedded artifact's size script posts to (WheelUI's `EmbedSize.handlerName`).
const SIZE: &str = "wheelSize";

/// The size script WheelUI's `EmbedSize.script` holds, read out of that Swift raw string, so the
/// phone's embeds and these run the same text.
fn size_script() -> String {
    swift_raw_string(include_str!("../../../../apple/WheelUI/Sources/WheelUI/EmbedSize.swift"), "script = #\"\"\"\n")
}
/// Whether the page makes sound: 1 while it does, muted and paused media aside. WebKit's own
/// property, observed on every page whose WebKit has it (`Pages::watch_sound`).
const SOUND: &str = "_isPlayingAudio";

/// The message handler `PageSoundScript` posts to.
const SOUND_LEVEL: &str = "wheelSound";

/// The message handler `PageFrames.script` posts to.
const FRAMES: &str = "wheelFrame";

/// The script WheelUI's `PageFrames.script` holds, read out of that Swift raw string.
fn frames_script() -> String {
    swift_raw_string(include_str!("../../../../apple/WheelUI/Sources/WheelUI/PageFrames.swift"), "script = #\"\"\"\n")
}

/// The script WheelUI's `PageSoundScript.script` holds, read out of that Swift raw string, so the
/// phone's pages and these say the same.
fn sound_script() -> String {
    swift_raw_string(include_str!("../../../../apple/WheelUI/Sources/WheelUI/PageSoundScript.swift"), "script = #\"\"\"\n")
}

/// Takes one frame's report into its page's: `loud`, `quiet` or `none`, and `new` for a new page.
fn heard_level(frames: &mut BTreeMap<String, bool>, frame: &str, state: &str) {
    match state {
        "loud" | "quiet" => {
            frames.insert(frame.to_owned(), state == "loud");
        }
        "new" => frames.clear(),
        _ => {
            frames.remove(frame);
        }
    }
}

/// Whether a page WebKit calls playing only sends silence: a frame runs web audio and none is loud.
fn silent(frames: &BTreeMap<String, bool>) -> bool {
    !frames.is_empty() && frames.values().all(|loud| !loud)
}

/// The key paths of a browser's view that change its chrome.
const OBSERVED: [&str; 6] = ["URL", "title", "loading", "estimatedProgress", "canGoBack", "canGoForward"];

/// The console script WheelUI's `BrowserConsole.script` holds, read out of that Swift raw string,
/// so the phone's browser and this one run the same text.
fn console_script() -> String {
    swift_raw_string(include_str!("../../../../apple/WheelUI/Sources/WheelUI/BrowserConsole.swift"), "script = #\"\"\"\n")
}

/// The text of the multi-line raw string in Swift `source` that opens with `opening`.
fn swift_raw_string(source: &str, opening: &str) -> String {
    let start = source.find(opening).map(|i| i + opening.len()).expect("the Swift file holds the script");
    let end = start + source[start..].find("\"\"\"#").expect("the script's closing delimiter");
    // Swift drops the closing delimiter's indentation from every line, and the newline before it.
    let body = source[start..end].trim_end_matches(' ');
    let indent = source[start..end].len() - body.len();
    body.strip_suffix('\n').unwrap_or(body).lines().map(|l| l.get(indent.min(l.len())..).unwrap_or("")).collect::<Vec<_>>().join("\n")
}

/// The last load that failed, shown over the page until the next one starts.
struct Failure {
    /// The address that failed, as the field shows it.
    address: String,
    /// The page to try again; None when wheeld refused the text as no page at all.
    target: Option<String>,
    message: String,
}

/// A browser pane's model: what WheelUI's `BrowserPane` held.
struct Browser {
    /// Whether wheeld runs on another machine, so a file page names a path this Mac does not have.
    remote: bool,
    /// The pane's home as the layout last named it; the browser goes there only on `go_home`.
    home: String,
    title: String,
    loading: bool,
    progress: f64,
    can_go_back: bool,
    can_go_forward: bool,
    failure: Option<Failure>,
    /// The handler of `wheel-loopback`, for a browser that reaches wheeld's machine's loopback.
    loopback: Option<Retained<PageScheme>>,
    /// The address the browser itself is loading, so its navigation is told from the page's own.
    own_load: Option<String>,
    /// Whether the person clicked the latest main-frame navigation or the pane was sent to it, so
    /// a response WebKit cannot show may go to the default browser.
    download_asked: bool,
    /// `download_asked` for the navigation last asked about, taken when it starts: a server
    /// redirect is asked about too and starts nothing, so it keeps the answer it began with.
    next_asked: bool,
    /// Whether the navigation last asked about was Back or Forward.
    back_forward: bool,
    waiting: Option<Waiting>,
    /// The folder, ending in `/`, that holds every file the web content process was let read.
    granted: Option<String>,
    /// Each time the page's scripts are made again; an older making that finishes late is dropped.
    scripts: u64,
}

/// An artifact's page: which artifact in which space directory (another of either is another
/// view, since the store and handler are bound to both), its store and its scheme handler.
struct Artifact {
    key: String,
    /// wheeld's page id: the page opens at `/artifacts/<id>/` and stays in that folder. A web pane's is its pane id.
    id: String,
    /// Where in that folder it opens; empty for an artifact.
    path: String,
    store: String,
    scheme: Retained<PageScheme>,
}

struct Page {
    view: Retained<WKWebView>,
    delegate: Retained<PageDelegate>,
    /// A browser's model; None for a web pane.
    browser: Option<Browser>,
    /// An artifact page's; None for a browser or a web pane on a plain URL.
    artifact: Option<Artifact>,
    /// A plugin page's `WebView{url}`: it navigates only to http, https and about, a new window in place.
    embedded: bool,
    /// The paired wheeld whose storage the view uses, None for the local one.
    server: Option<String>,
    /// The page the view is on, or the one it was given before anything committed.
    url: String,
    /// Each finished load's title.
    loads: Vec<String>,
    /// Loads that failed, a stopped or replaced one aside: what waits on a load (a shot) stops waiting.
    failures: u32,
    /// Whether what it shows arrived whole.
    load: PageLoad,
    reloads: u64,
    /// When the page last loaded again because its content process ended.
    lost_at: Option<Instant>,
    /// The main frame's last HTTP status.
    status: Option<isize>,
    /// The page's visible text after the last load.
    text: Option<String>,
    /// A browser page's frames for `eval_frame`, oldest first, one per address.
    subframes: Vec<(String, Retained<WKFrameInfo>)>,
}

/// The browser and web pages of one window, by pane id.
pub struct Pages {
    me: Weak<Pages>,
    /// While Pages ends a web content process itself (`end_process`), which WebKit reports as a loss.
    ending: Cell<bool>,
    frames: UnboundedSender<Frame>,
    pages: RefCell<HashMap<String, Page>>,
    /// The view [`Pages::warm`] made to start the web content process.
    warm: RefCell<Option<Retained<WKWebView>>>,
    /// What the browsers logged, the last 200 lines, for the check's report.
    logs: RefCell<VecDeque<String>>,
    errors: RefCell<Vec<String>>,
    /// The panes whose snapshot has not answered yet.
    waiting: RefCell<BTreeSet<String>>,
    /// The pages that make sound now.
    sounding: RefCell<BTreeSet<String>>,
    /// By page, then frame: whether what it sends to the speakers is above silence.
    levels: RefCell<BTreeMap<String, BTreeMap<String, bool>>>,
    gpu: GpuWatch,
    /// What pictures a page: `record`, `composite` and the visibility hold; None on the phone.
    capture: Option<Capture>,
    /// The windows pages opened with `window.open`, and the id the next one gets.
    #[cfg(target_os = "macos")]
    popups: RefCell<Vec<Popup>>,
    #[cfg(target_os = "macos")]
    next_popup: Cell<u64>,
}

pub struct DelegateIvars {
    pane: String,
    pages: Weak<Pages>,
}

define_class!(
    /// One page's navigation, UI, console and key-value observer: each call goes to its pane's model.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WheelPageDelegate"]
    #[ivars = DelegateIvars]
    pub struct PageDelegate;

    unsafe impl NSObjectProtocol for PageDelegate {}

    unsafe impl WKNavigationDelegate for PageDelegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_action(&self, _web: &WKWebView, action: &WKNavigationAction, handler: &DynBlock<dyn Fn(WKNavigationActionPolicy)>) {
            let Some(p) = self.pages() else { return handler.call((WKNavigationActionPolicy::Allow,)) };
            let pane = &self.ivars().pane;
            if !p.allows(pane, action) {
                return handler.call((WKNavigationActionPolicy::Cancel,));
            }
            #[cfg(target_os = "macos")]
            if p.reads_wider(pane, action) {
                return handler.call((WKNavigationActionPolicy::Cancel,));
            }
            if unsafe { action.targetFrame() }.is_none_or(|f: Retained<WKFrameInfo>| unsafe { f.isMainFrame() }) {
                let back_forward = unsafe { action.navigationType() } == WKNavigationType::BackForward;
                p.with_browser(pane, |_, b| b.back_forward = back_forward);
            }
            // A loopback browser's page starts with the scripts its address wants, made before it loads.
            let handler = handler.copy();
            p.prepare(pane, action, move || handler.call((WKNavigationActionPolicy::Allow,)));
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(&self, _web: &WKWebView, response: &WKNavigationResponse, handler: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>) {
            let allow = self.pages().is_none_or(|p| p.shows(&self.ivars().pane, response));
            handler.call((if allow { WKNavigationResponsePolicy::Allow } else { WKNavigationResponsePolicy::Cancel },));
        }

        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn did_start(&self, _web: &WKWebView, _navigation: Option<&WKNavigation>) {
            if let Some(p) = self.pages() {
                p.started(&self.ivars().pane);
            }
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn did_commit(&self, _web: &WKWebView, _navigation: Option<&WKNavigation>) {
            if let Some(p) = self.pages() {
                p.settled(&self.ivars().pane);
            }
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish(&self, _web: &WKWebView, _navigation: Option<&WKNavigation>) {
            if let Some(p) = self.pages() {
                p.finished(&self.ivars().pane);
            }
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn did_fail(&self, _web: &WKWebView, _navigation: Option<&WKNavigation>, error: &NSError) {
            if let Some(p) = self.pages() {
                p.settled(&self.ivars().pane);
                p.failed(&self.ivars().pane, error, false);
            }
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn did_fail_provisional(&self, _web: &WKWebView, _navigation: Option<&WKNavigation>, error: &NSError) {
            if let Some(p) = self.pages() {
                p.settled(&self.ivars().pane);
                p.failed(&self.ivars().pane, error, true);
            }
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn content_terminated(&self, _web: &WKWebView) {
            if let Some(p) = self.pages() {
                p.content_ended(&self.ivars().pane);
            }
        }
    }

    unsafe impl WKUIDelegate for PageDelegate {
        #[unsafe(method(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create_web_view(&self, web: &WKWebView, configuration: &WKWebViewConfiguration, action: &WKNavigationAction, features: &WKWindowFeatures) -> *mut WKWebView {
            // A web pane or an artifact page opens no window of its own; its delegate is for the file chooser.
            let pane = &self.ivars().pane;
            let popup = self.pages().filter(|p| p.is_browser(pane) || p.is_embedded(pane)).and_then(|p| p.new_window(pane, web, configuration, action, features));
            popup.map_or(std::ptr::null_mut(), Retained::autorelease_return)
        }

        // The phone's WebKit shows its own chooser.
        #[cfg(target_os = "macos")]
        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn run_open_panel(&self, web: &WKWebView, parameters: &WKOpenPanelParameters, _frame: &WKFrameInfo, handler: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>) {
            platform::choose_files(web, parameters, handler, |line| {
                if let Some(p) = self.pages() {
                    p.log(format!("pane {}: {line}", self.ivars().pane));
                }
            });
        }
    }

    unsafe impl WKScriptMessageHandler for PageDelegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            let Some(p) = self.pages() else { return };
            let body = unsafe { message.body() };
            let name = unsafe { message.name() }.to_string();
            if name == cookie_jar::HANDLER {
                if let Some(line) = body.downcast_ref::<NSString>() {
                    p.page_set_cookie(&self.ivars().pane, &line.to_string());
                }
            } else if name == SIZE {
                if let Some(height) = body.downcast_ref::<NSNumber>().map(NSNumber::as_f64) {
                    p.emit(json!({"event": "embed_size", "pane": self.ivars().pane, "height": height}));
                }
            } else if name == FRAMES {
                p.frame_heard(&self.ivars().pane, message);
            } else if name == SOUND_LEVEL {
                // A popup shares its opener's handlers; only the pane's own view speaks for the pane.
                // The binding offers `webView` on macOS only; iOS has the same property.
                let from: Option<Retained<WKWebView>> = unsafe { objc2::msg_send![message, webView] };
                if from.is_some() && from == p.view(&self.ivars().pane) {
                    p.sound_level(&self.ivars().pane, &body);
                }
            } else {
                p.console(&self.ivars().pane, &body);
            }
        }
    }

    impl PageDelegate {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe(&self, key: Option<&NSString>, _object: Option<&AnyObject>, _change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>, _context: *mut c_void) {
            let Some(p) = self.pages() else { return };
            if key.is_some_and(|k| k.to_string() == SOUND) {
                p.sound_changed(&self.ivars().pane);
            } else {
                p.observed(&self.ivars().pane);
            }
        }
    }
);

impl PageDelegate {
    fn new(pane: &str, pages: Weak<Pages>) -> Retained<Self> {
        let this = main_thread().alloc::<Self>().set_ivars(DelegateIvars { pane: pane.to_owned(), pages });
        // SAFETY: NSObject's init.
        unsafe { msg_send![super(this), init] }
    }

    fn pages(&self) -> Option<Rc<Pages>> {
        self.ivars().pages.upgrade()
    }
}

/// `f` run once by a block WebKit may hold as `Fn`.
fn once<A, F: FnOnce(A) + 'static>(f: F) -> impl Fn(A) + 'static {
    let cell = Cell::new(Some(f));
    move |a| {
        if let Some(f) = cell.take() {
            f(a)
        }
    }
}

/// Whether a plugin page's `WebView{url}` may go to `target` (`EmbeddedWebLoader.allowed`).
fn embedded_allows(target: Option<&NSURL>) -> bool {
    target.and_then(|t| t.scheme()).is_some_and(|s| embedded_scheme(&s.to_string()))
}

fn embedded_scheme(scheme: &str) -> bool {
    matches!(scheme.to_lowercase().as_str(), "http" | "https" | "about")
}

/// The page in the frame that started `action`, when WebKit names one.
fn source_page(action: &WKNavigationAction) -> Option<String> {
    let frame: Option<Retained<WKFrameInfo>> = unsafe { action.sourceFrame() };
    frame.and_then(|f| unsafe { f.request() }.URL()).map(|u| absolute(&u))
}

/// `url`'s path with `.` and `..` resolved; a folder's ends in `/`.
fn folder_path(url: &NSURL) -> String {
    let Some(url) = url.standardizedURL() else { return String::new() };
    let path = url.path().map(|p| p.to_string()).unwrap_or_default();
    if url.hasDirectoryPath() && !path.ends_with('/') { format!("{path}/") } else { path }
}

/// Whether a process that was let read the folder `granted` reads more than the folder `folder`.
fn holds_more(granted: Option<&str>, folder: &str) -> bool {
    granted.is_some_and(|g| !g.starts_with(folder))
}

/// End `view`'s web content process, and with it what it was let read; its history stays.
fn end_web_process(view: &WKWebView) {
    let kill = sel!(_killWebContentProcessAndResetState);
    if view.respondsToSelector(kill) {
        // SAFETY: WebKit's own selector, which takes nothing and returns nothing.
        let _: () = unsafe { msg_send![view, _killWebContentProcessAndResetState] };
    }
}

fn url_of(text: &str) -> Option<Retained<NSURL>> {
    NSURL::URLWithString(&NSString::from_str(text))
}

/// A navigation that started and has not committed: `WKWebView.reload()` would load the page it is leaving.
struct Waiting {
    /// The history entry Back or Forward is on the way to: going to it again keeps the pages ahead.
    entry: Option<Retained<WKBackForwardListItem>>,
}

/// Whether `view`'s address is its current history entry's: false from a load's first moment, before
/// the delegate hears it start.
fn committed(view: &WKWebView) -> bool {
    let current = unsafe { view.backForwardList().currentItem() };
    let (Some(url), Some(item)) = (unsafe { view.URL() }, current) else { return false };
    let item = unsafe { item.URL() };
    absolute(&item) == absolute(&url)
}

fn absolute(url: &NSURL) -> String {
    url.absoluteString().map(|s| s.to_string()).unwrap_or_default()
}

/// What a file URL names as a path, or what a web one is.
fn address_of(url: &NSURL) -> String {
    if url.isFileURL() { url.path().map(|p| p.to_string()).unwrap_or_default() } else { absolute(url) }
}

/// `text` as a JavaScript string literal.
pub(crate) fn literal(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
}

/// A script's result as JSON text (sorted keys); `undefined` and `null` are `null`.
fn json_text(value: Option<&AnyObject>) -> Option<String> {
    let Some(value) = value else { return Some("null".into()) };
    if value.downcast_ref::<objc2_foundation::NSNull>().is_some() {
        return Some("null".into());
    }
    let array = NSArray::from_slice(&[value]);
    if !unsafe { NSJSONSerialization::isValidJSONObject(&array) } {
        return None;
    }
    let data = unsafe { NSJSONSerialization::dataWithJSONObject_options_error(&array, NSJSONWritingOptions::SortedKeys) }.ok()?;
    let text = String::from_utf8(data.to_vec()).ok()?;
    Some(text.strip_prefix('[')?.strip_suffix(']')?.to_owned())
}

/// Whether this WebKit says when a page makes sound.
fn has_sound(view: &WKWebView) -> bool {
    view.respondsToSelector(objc2::sel!(_isPlayingAudio))
}

/// What a page threw, as the page worded it.
fn script_message(error: &NSError) -> String {
    let message = error.userInfo().objectForKey(&NSString::from_str("WKJavaScriptExceptionMessage"));
    message.and_then(|m| m.downcast::<NSString>().ok()).map_or_else(|| error.localizedDescription().to_string(), |m| m.to_string())
}

/// Silences `view`'s page for good, media it would start later included. A dropped view's page plays on
/// until whatever still holds the view (a recording, a snapshot) lets go. WebKit's private `_close` would
/// also never run the callback a capture that is starting waits on (`capture::hold`).
pub(crate) fn silence(view: &WKWebView) {
    unsafe { view.setAllMediaPlaybackSuspended_completionHandler(true, None) };
}

/// `script` evaluated in `view`; `done` gets the result or the page's error.
pub(crate) fn evaluate(view: &WKWebView, script: &str, done: impl FnOnce(Result<Option<Retained<AnyObject>>, String>) + 'static) {
    let done = once(done);
    let block = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
        // SAFETY: WebKit hands the block its result and error, each nil or alive for the call.
        let outcome = match unsafe { error.as_ref() } {
            Some(error) => Err(script_message(error)),
            None => Ok(unsafe { Retained::retain(value) }),
        };
        done(outcome);
    });
    unsafe { view.evaluateJavaScript_completionHandler(&NSString::from_str(script), Some(&block)) };
}

/// `script` evaluated in `frame` of `view`'s page, as [`evaluate`].
fn evaluate_in(view: &WKWebView, frame: &WKFrameInfo, script: &str, done: impl FnOnce(Result<Option<Retained<AnyObject>>, String>) + 'static) {
    let done = once(done);
    let block = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
        // SAFETY: WebKit hands the block its result and error, each nil or alive for the call.
        let outcome = match unsafe { error.as_ref() } {
            Some(error) => Err(script_message(error)),
            None => Ok(unsafe { Retained::retain(value) }),
        };
        done(outcome);
    });
    let world = unsafe { WKContentWorld::pageWorld(main_thread()) };
    unsafe { view.evaluateJavaScript_inFrame_inContentWorld_completionHandler(&NSString::from_str(script), Some(frame), &world, Some(&block)) };
}

/// `call` run on the page's drive object (`drive.js`): `observe()`, `target(id)`, `focus(id, replace)`, `scroll(id, dx, dy)`.
pub(crate) fn drive(call: &str) -> String {
    format!("({}).{call}", include_str!("drive.js").trim_end().trim_end_matches(';'))
}

/// `script`'s result as text, for a script that returns a string.
pub(crate) fn evaluate_text(view: &WKWebView, script: &str, done: impl FnOnce(Result<Option<String>, String>) + 'static) {
    evaluate(view, script, move |r| done(r.map(|v| v.and_then(|v| v.downcast::<NSString>().ok()).map(|s| s.to_string()))));
}

/// `body`, an async function's body, run in Wheel's own script world, which the page's scripts cannot
/// reach; `done` gets the string it returns, or why it did not finish.
#[cfg(target_os = "macos")]
pub(crate) fn evaluate_apart(view: &WKWebView, body: &str, done: impl FnOnce(Result<Option<String>, String>) + 'static) {
    let done = once(done);
    let block = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
        // SAFETY: WebKit hands the block its result and error, each nil or alive for the call.
        done(match unsafe { error.as_ref() } {
            Some(error) => Err(script_message(error)),
            None => Ok(unsafe { Retained::retain(value) }.and_then(|v| v.downcast::<NSString>().ok()).map(|s| s.to_string())),
        });
    });
    let world = unsafe { WKContentWorld::defaultClientWorld(main_thread()) };
    unsafe { view.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(&NSString::from_str(body), None, None, &world, Some(&block)) };
}

/// Waits for the page's next animation frame to be drawn (two `requestAnimationFrame`s: the first
/// runs with the page's own frame callbacks, the second after that frame painted), or 250 ms when
/// WebKit gives the page no frames (it counts it hidden). Run in Wheel's own script world, so it
/// never touches the page's globals.
const NEXT_FRAME: &str = "await new Promise(done => { requestAnimationFrame(() => requestAnimationFrame(done)); setTimeout(done, 250); });";

/// The view's own drawing of the page once it has drawn its next animation frame, or why WebKit drew
/// none: a WebGL or canvas page draws only in its frames, so a page that just loaded may not have
/// drawn yet.
pub fn snapshot_image(view: &WKWebView, configuration: Option<&WKSnapshotConfiguration>, done: impl FnOnce(Result<Retained<Image>, String>) + 'static) {
    let view_after = view.retain();
    let configuration = configuration.map(|c| c.retain());
    after_next_frame(view, move || snapshot_now(&view_after, configuration.as_deref(), done));
}

/// Run `then` once the page has drawn its next animation frame (`NEXT_FRAME`); a page whose script
/// fails, or that runs none, goes on as it is.
fn after_next_frame(view: &WKWebView, then: impl FnOnce() + 'static) {
    let then = once(move |()| then());
    let block = RcBlock::new(move |_: *mut AnyObject, _: *mut NSError| then(()));
    let world = unsafe { WKContentWorld::defaultClientWorld(main_thread()) };
    unsafe { view.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(&NSString::from_str(NEXT_FRAME), None, None, &world, Some(&block)) };
}

/// The view's own drawing of the page as it is now, or why WebKit drew none: a movie's frames, which
/// must not wait for the page's.
pub fn snapshot_now(view: &WKWebView, configuration: Option<&WKSnapshotConfiguration>, done: impl FnOnce(Result<Retained<Image>, String>) + 'static) {
    let done = once(done);
    let block = RcBlock::new(move |image: *mut Image, error: *mut NSError| {
        // SAFETY: WebKit hands the block an image or an error, each nil or alive for the call.
        let outcome = match unsafe { Retained::retain(image) } {
            Some(image) => Ok(image),
            None => Err(format!("WebKit drew no image: {}", unsafe { error.as_ref() }.map_or("no error".into(), |e| e.localizedDescription().to_string()))),
        };
        done(outcome);
    });
    unsafe { view.takeSnapshotWithConfiguration_completionHandler(configuration, &block) };
}

/// The page as `view` draws it, the part in view, or with `full` the whole document as one tall image, as a PNG.
pub fn shot_page(view: &WKWebView, full: bool, done: impl FnOnce(Result<Vec<u8>, String>) + 'static) {
    let encode = |r: Result<Retained<Image>, String>| r.and_then(|i| platform::image_png(&i).ok_or_else(|| "the drawing could not be encoded as a PNG".to_owned()));
    if !full {
        snapshot_image(view, None, move |r| done(encode(r)));
        return;
    }
    let size = "JSON.stringify([Math.max(document.documentElement.scrollWidth, document.body ? document.body.scrollWidth : 0), Math.max(document.documentElement.scrollHeight, document.body ? document.body.scrollHeight : 0)])";
    let view2 = view.retain();
    evaluate_text(view, size, move |r| {
        let size = r.ok().flatten().and_then(|t| serde_json::from_str::<[f64; 2]>(&t).ok()).filter(|[w, h]| *w > 0. && *h > 0.);
        let configuration = size.map(|[w, h]| {
            let c = unsafe { WKSnapshotConfiguration::new(main_thread()) };
            unsafe {
                c.setRect(NSRect::new(NSPoint::ZERO, NSSize::new(w, h)));
                c.setSnapshotWidth(Some(&NSNumber::new_f64(w)));
            }
            c
        });
        snapshot_image(&view2, configuration.as_deref(), move |r| done(encode(r)));
    });
}

impl Pages {
    pub fn new(frames: UnboundedSender<Frame>, capture: Option<Capture>) -> Rc<Self> {
        let pages = Rc::new_cyclic(|me| Self {
            me: me.clone(),
            frames,
            pages: RefCell::default(),
            warm: RefCell::default(),
            logs: RefCell::default(),
            errors: RefCell::default(),
            waiting: RefCell::default(),
            sounding: RefCell::default(),
            levels: RefCell::default(),
            gpu: GpuWatch::default(),
            capture,
            #[cfg(target_os = "macos")]
            popups: RefCell::default(),
            ending: Cell::new(false),
            #[cfg(target_os = "macos")]
            next_popup: Cell::new(1),
        });
        pages.gpu.start(pages.me.clone());
        pages
    }

    /// A GPU process WebKit gave up on and the platform stopped: load every page again so each
    /// draws through a new one.
    #[cfg(target_os = "macos")]
    pub(crate) fn check_gpu(&self) {
        let views: Vec<Retained<WKWebView>> = self.pages.borrow().values().map(|p| p.view.clone()).collect();
        let Some(pid) = self.gpu.check(&views) else { return };
        let panes: Vec<String> = self.pages.borrow().keys().cloned().collect();
        for pane in panes {
            self.lost(&pane, &format!("WebKit's GPU process {pid} stopped answering"));
        }
    }

    /// The status of the document `pane`'s main frame loaded.
    pub(crate) fn document_status(&self, pane: &str, code: isize) {
        if let Some(page) = self.pages.borrow_mut().get_mut(pane) {
            page.status = Some(code);
        }
    }

    /// The load of `pane`'s page a request made now belongs to.
    pub(crate) fn loading(&self, pane: &str) -> Option<u64> {
        self.pages.borrow().get(pane).and_then(|p| p.load.loading())
    }

    /// A request of load `number` of `pane`'s page never reached wheeld.
    pub(crate) fn lost_request(&self, pane: &str, number: u64) {
        if let Some(page) = self.pages.borrow_mut().get_mut(pane) {
            page.load.lost(number);
        }
    }

    pub(crate) fn log(&self, line: String) {
        let mut logs = self.logs.borrow_mut();
        logs.push_back(line);
        while logs.len() > 200 {
            logs.pop_front();
        }
    }

    fn emit(&self, value: Value) {
        match Frame::event(value) {
            Ok(frame) => {
                let _ = self.frames.unbounded_send(frame);
            }
            Err(error) => eprintln!("wheel-gpui: the pane host made an event it cannot read: {error}"),
        }
    }

    /// Answer a daemon request the view relayed; a picture or movie stays bytes.
    fn answer(&self, answer: Answer) {
        let _ = self.frames.unbounded_send(Frame::Answer(answer));
    }

    /// The web view showing `pane`'s page, when it has one.
    pub fn view(&self, pane: &str) -> Option<Retained<WKWebView>> {
        self.pages.borrow().get(pane).map(|p| p.view.clone())
    }

    fn is_artifact(&self, pane: &str) -> bool {
        self.pages.borrow().get(pane).is_some_and(|p| p.artifact.is_some())
    }

    /// The page id an artifact page stays inside.
    fn artifact_id(&self, pane: &str) -> Option<String> {
        self.pages.borrow().get(pane).and_then(|p| p.artifact.as_ref()).map(|a| a.id.clone())
    }

    fn is_embedded(&self, pane: &str) -> bool {
        self.pages.borrow().get(pane).is_some_and(|p| p.embedded)
    }

    fn is_browser(&self, pane: &str) -> bool {
        self.pages.borrow().get(pane).is_some_and(|p| p.browser.is_some())
    }

    /// Launch the web content process: a view with a blank page, kept and shown nowhere, so the first
    /// pane's view finds the process running. Does nothing once done.
    pub fn warm(&self) {
        if self.warm.borrow().is_some() {
            return;
        }
        let configuration = unsafe { WKWebViewConfiguration::new(main_thread()) };
        let view = platform::pane_view(&configuration);
        unsafe { drop(view.loadHTMLString_baseURL(&NSString::from_str(""), None)) };
        *self.warm.borrow_mut() = Some(view);
    }

    /// A browser on `url`, or a web pane on the plain URL `url`, in `slot`. Opening a browser
    /// again makes `url` its home; opening a web pane again on another URL loads it.
    /// With `loopback`, the browser reaches the loopback of the machine wheeld runs on through it.
    /// `server` is the paired wheeld the pane is on, None for the local one: the page's cookies and
    /// site data are that wheeld's alone, and a view made for another wheeld is never reused.
    pub fn open(&self, pane: &str, slot: &Slot, browser: bool, url: &str, server: Option<&str>, loopback: Option<&Daemon>) {
        let again = self.pages.borrow().get(pane).filter(|p| p.artifact.is_none() && !p.embedded && p.server.as_deref() == server).map(|p| (p.browser.is_some(), p.url.clone()));
        if again.is_none() {
            self.close(pane);
        }
        match again {
            Some((true, _)) if browser => {
                if let Some(b) = self.pages.borrow_mut().get_mut(pane).and_then(|p| p.browser.as_mut()) {
                    b.home = url.to_owned();
                }
                return;
            }
            Some((false, was)) if !browser => {
                if was != url {
                    self.pages.borrow_mut().get_mut(pane).unwrap().url = url.to_owned();
                    if let (Some(view), Some(target)) = (self.view(pane), url_of(url)) {
                        unsafe { view.loadRequest(&NSURLRequest::requestWithURL(&target)) };
                    }
                }
                return;
            }
            Some(_) => self.close(pane),
            None => {}
        }
        let mtm = main_thread();
        let delegate = PageDelegate::new(pane, self.me.clone());
        let configuration = unsafe { WKWebViewConfiguration::new(mtm) };
        no_popups_unasked(&configuration);
        keep_apart(&configuration, server);
        let scheme = loopback.filter(|_| browser).map(|daemon| PageScheme::loopback(pane, daemon.clone(), self.me.clone()));
        if let Some(scheme) = &scheme {
            unsafe {
                configuration.setURLSchemeHandler_forURLScheme(Some(ProtocolObject::from_ref(&**scheme)), &NSString::from_str(loopback::SCHEME));
                configuration.userContentController().addScriptMessageHandler_name(ProtocolObject::from_ref(&*delegate), &NSString::from_str(cookie_jar::HANDLER));
            }
        }
        if browser {
            let controller = unsafe { configuration.userContentController() };
            let script = unsafe {
                WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                    WKUserScript::alloc(mtm),
                    &NSString::from_str(&console_script()),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    false,
                )
            };
            unsafe {
                controller.addUserScript(&script);
                controller.addScriptMessageHandler_name(ProtocolObject::from_ref(&*delegate), &NSString::from_str(CONSOLE));
                controller.addScriptMessageHandler_name(ProtocolObject::from_ref(&*delegate), &NSString::from_str(FRAMES));
                controller.addUserScript(&WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                    WKUserScript::alloc(mtm),
                    &NSString::from_str(&frames_script()),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    false,
                ));
            }
        }
        let view = platform::pane_view(&configuration);
        unsafe {
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            if browser {
                view.setAllowsBackForwardNavigationGestures(true);
                // Shows the pane under Safari's Develop menu.
                view.setInspectable(true);
                for key in OBSERVED {
                    view.addObserver_forKeyPath_options_context(&delegate, &NSString::from_str(key), NSKeyValueObservingOptions::New, std::ptr::null_mut());
                }
            }
        }
        self.watch_sound(&view, &delegate);
        view.setFrame(slot.bounds());
        slot.addSubview(&view);
        let model = browser.then(|| Browser {
            remote: server.is_some(),
            home: url.to_owned(),
            title: String::new(),
            loading: false,
            progress: 0.,
            can_go_back: false,
            can_go_forward: false,
            failure: None,
            loopback: scheme,
            own_load: None,
            download_asked: false,
            next_asked: false,
            back_forward: false,
            waiting: None,
            granted: None,
            scripts: 0,
        });
        self.pages
            .borrow_mut()
            .insert(pane.to_owned(), Page { view, delegate, browser: model, artifact: None, embedded: false, server: server.map(str::to_owned), url: url.to_owned(), loads: vec![], failures: 0, load: PageLoad::default(), reloads: 0, lost_at: None, status: None, text: None, subframes: vec![] });
        if browser {
            self.go(pane, url);
        } else if let (Some(view), Some(target)) = (self.view(pane), url_of(url)) {
            unsafe { view.loadRequest(&NSURLRequest::requestWithURL(&target)) };
        }
    }

    /// A plugin page's `WebView{url}` in `slot`, as WheelUI's `EmbeddedWebLoader` makes it: a WKWebView
    /// with the wheeld's data store (`keep_apart`), loading `url` once and again only when it names another.
    pub fn open_embedded(&self, key: &str, slot: &Slot, url: &str, server: Option<&str>) {
        let again = self.pages.borrow().get(key).filter(|p| p.embedded && p.server.as_deref() == server).map(|p| p.url.clone());
        match again {
            Some(was) if was == url => return,
            Some(_) => {
                self.pages.borrow_mut().get_mut(key).unwrap().url = url.to_owned();
                if let (Some(view), Some(target)) = (self.view(key), url_of(url)) {
                    unsafe { drop(view.loadRequest(&NSURLRequest::requestWithURL(&target))) };
                }
                return;
            }
            None => self.close(key),
        }
        let mtm = main_thread();
        let delegate = PageDelegate::new(key, self.me.clone());
        let configuration = unsafe { WKWebViewConfiguration::new(mtm) };
        keep_apart(&configuration, server);
        let view = platform::pane_view(&configuration);
        unsafe {
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        }
        self.watch_sound(&view, &delegate);
        view.setFrame(slot.bounds());
        slot.addSubview(&view);
        self.pages
            .borrow_mut()
            .insert(key.to_owned(), Page { view, delegate, browser: None, artifact: None, embedded: true, server: server.map(str::to_owned), url: url.to_owned(), loads: vec![], failures: 0, load: PageLoad::default(), reloads: 0, lost_at: None, status: None, text: None, subframes: vec![] });
        if let (Some(view), Some(target)) = (self.view(key), url_of(url)) {
            unsafe { drop(view.loadRequest(&NSURLRequest::requestWithURL(&target))) };
        }
    }

    /// Artifact `name` (`scope` project or machine) of the space at `cwd` in `slot`: its page at
    /// `wheel-page://pages/artifacts/<pane>/`, fetched from `daemon`.
    /// Opening the same artifact for the same space again keeps the view.
    pub fn open_artifact(&self, pane: &str, slot: &Slot, page: &ServedPage, cwd: &str, daemon: &Daemon) {
        self.open_artifact_page(pane, pane, slot, page, cwd, daemon, false);
    }

    /// Artifact `name`'s page `id` under `key`: a web pane's own (`id` its pane id), or a plugin page's
    /// `WebView{artifact}` (`id` the page wheeld keeps for it). Another page id is another view.
    /// An `embedded` page is see-through, and says how tall its document is (`embed_size`).
    #[allow(clippy::too_many_arguments)]
    pub fn open_artifact_page(&self, key: &str, id: &str, slot: &Slot, page: &ServedPage, cwd: &str, daemon: &Daemon, embedded: bool) {
        let pane = key;
        let ServedPage { name, scope, path } = page;
        // Another wheeld, or the same one trusted by another certificate, is another view.
        let key = format!("{scope}/{name}\n{path}\n{cwd}\n{id}\n{:?}\n{}\n{}", daemon.server, daemon.ws.split('?').next().unwrap_or_default(), daemon.pin.as_deref().unwrap_or_default());
        if self.pages.borrow().get(pane).and_then(|p| p.artifact.as_ref()).is_some_and(|a| a.key == key) {
            return;
        }
        self.close(pane);
        let mtm = main_thread();
        let store = artifact_page::store_id(daemon.server.as_deref(), cwd, scope == "machine", name);
        let configuration = unsafe { WKWebViewConfiguration::new(mtm) };
        no_popups_unasked(&configuration);
        use_store(&configuration, &store);
        let scheme = PageScheme::new(pane, id, daemon.clone(), self.me.clone());
        unsafe { configuration.setURLSchemeHandler_forURLScheme(Some(ProtocolObject::from_ref(&*scheme)), &NSString::from_str(artifact_page::SCHEME)) };
        let delegate = PageDelegate::new(pane, self.me.clone());
        if embedded {
            let controller = unsafe { configuration.userContentController() };
            let script = unsafe {
                WKUserScript::initWithSource_injectionTime_forMainFrameOnly(WKUserScript::alloc(mtm), &NSString::from_str(&size_script()), WKUserScriptInjectionTime::AtDocumentEnd, true)
            };
            unsafe {
                controller.addUserScript(&script);
                controller.addScriptMessageHandler_name(ProtocolObject::from_ref(&*delegate), &NSString::from_str(SIZE));
            }
        }
        let view = platform::pane_view(&configuration);
        unsafe {
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        }
        if embedded {
            platform::make_transparent(&view);
        }
        self.watch_sound(&view, &delegate);
        view.setFrame(slot.bounds());
        slot.addSubview(&view);
        let url = artifact_page::page_url(id, path);
        self.pages.borrow_mut().insert(
            pane.to_owned(),
            Page { view, delegate, browser: None, artifact: Some(Artifact { key, id: id.to_owned(), path: path.clone(), store, scheme }), embedded: false, server: daemon.server.clone(), url: url.clone(), loads: vec![], failures: 0, load: PageLoad::default(), reloads: 0, lost_at: None, status: None, text: None, subframes: vec![] },
        );
        self.load_page(pane);
    }

    /// Open an artifact pane's page address, which also serves as its reload: `WKWebView.reload()`
    /// does nothing when the first load never committed (wheeld was down).
    fn load_page(&self, pane: &str) {
        let Some(address) = self.pages.borrow().get(pane).and_then(|p| p.artifact.as_ref()).map(|a| artifact_page::page_url(&a.id, &a.path)) else { return };
        if let (Some(view), Some(target)) = (self.view(pane), url_of(&address)) {
            unsafe { drop(view.loadRequest(&NSURLRequest::requestWithURL(&target))) };
        }
    }

    /// Drop `pane`'s page: its sound, observers, console handler, scheme handler's requests and view.
    pub fn close(&self, pane: &str) {
        let Some(page) = self.pages.borrow_mut().remove(pane) else { return };
        self.waiting.borrow_mut().remove(pane);
        if has_sound(&page.view) {
            // SAFETY: `watch_sound` added it to every page whose WebKit has the property.
            unsafe { page.view.removeObserver_forKeyPath(&page.delegate, &NSString::from_str(SOUND)) };
            unsafe { page.view.configuration().userContentController().removeScriptMessageHandlerForName(&NSString::from_str(SOUND_LEVEL)) };
        }
        self.levels.borrow_mut().remove(pane);
        self.set_sounding(pane, false);
        silence(&page.view);
        #[cfg(target_os = "macos")]
        platform::dismiss_chooser(&page.view);
        unsafe {
            if page.browser.is_some() {
                for key in OBSERVED {
                    page.view.removeObserver_forKeyPath(&page.delegate, &NSString::from_str(key));
                }
                page.view.configuration().userContentController().removeScriptMessageHandlerForName(&NSString::from_str(CONSOLE));
                page.view.configuration().userContentController().removeScriptMessageHandlerForName(&NSString::from_str(FRAMES));
            }
            if let Some(scheme) = page.browser.as_ref().and_then(|b| b.loopback.as_ref()) {
                page.view.stopLoading();
                scheme.close();
                page.view.configuration().userContentController().removeScriptMessageHandlerForName(&NSString::from_str(cookie_jar::HANDLER));
            }
            page.view.setNavigationDelegate(None);
            page.view.setUIDelegate(None);
            if let Some(a) = &page.artifact {
                page.view.stopLoading();
                a.scheme.close();
                page.view.configuration().userContentController().removeScriptMessageHandlerForName(&NSString::from_str(SIZE));
            }
        }
        page.view.removeFromSuperview();
    }

    /// Hear `view` start and stop making sound.
    fn watch_sound(&self, view: &WKWebView, delegate: &PageDelegate) {
        if has_sound(view) {
            // SAFETY: `close` removes it before the view and its delegate go.
            unsafe { view.addObserver_forKeyPath_options_context(delegate, &NSString::from_str(SOUND), NSKeyValueObservingOptions::New, std::ptr::null_mut()) };
            let mtm = main_thread();
            // SAFETY: `close` removes the handler; the script goes with the view's configuration.
            unsafe {
                let controller = view.configuration().userContentController();
                let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(WKUserScript::alloc(mtm), &NSString::from_str(&sound_script()), WKUserScriptInjectionTime::AtDocumentStart, false);
                controller.addUserScript(&script);
                controller.addScriptMessageHandler_name(ProtocolObject::from_ref(delegate), &NSString::from_str(SOUND_LEVEL));
            }
        } else {
            self.log(format!("sound: this WebKit has no {SOUND}, so no page is marked as sounding"));
        }
    }

    fn sound_changed(&self, pane: &str) {
        let Some(view) = self.view(pane) else { return };
        // SAFETY: a BOOL property the view was asked for when it was observed.
        let playing: bool = unsafe { msg_send![&*view, _isPlayingAudio] };
        let quiet = self.levels.borrow().get(pane).is_some_and(silent);
        self.set_sounding(pane, playing && !quiet);
    }

    /// A frame of `pane`'s page said what it sends to the speakers.
    fn sound_level(&self, pane: &str, body: &AnyObject) {
        let Some(report) = body.downcast_ref::<NSDictionary>() else { return };
        let word = |key: &str| report.objectForKey(&*NSString::from_str(key)).and_then(|v| v.downcast::<NSString>().ok()).map(|s| s.to_string());
        let (Some(frame), Some(state)) = (word("frame"), word("state")) else { return };
        heard_level(self.levels.borrow_mut().entry(pane.to_owned()).or_default(), &frame, &state);
        self.sound_changed(pane);
    }

    /// Say it once per change.
    fn set_sounding(&self, pane: &str, playing: bool) {
        let changed = if playing { self.sounding.borrow_mut().insert(pane.to_owned()) } else { self.sounding.borrow_mut().remove(pane) };
        if changed {
            self.emit(json!({"event": "audio", "pane": pane, "playing": playing}));
        }
    }

    pub fn close_all(&self) {
        #[cfg(target_os = "macos")]
        let ids: Vec<u64> = self.popups.borrow().iter().map(|p| p.id).collect();
        #[cfg(target_os = "macos")]
        for id in ids {
            self.close_popup(id);
        }
        let panes: Vec<String> = self.pages.borrow().keys().cloned().collect();
        for pane in panes {
            self.close(&pane);
        }
    }

    /// What the GPUI view draws a browser's chrome from.
    fn state(&self, pane: &str) -> Option<Value> {
        let pages = self.pages.borrow();
        let page = pages.get(pane)?;
        let b = page.browser.as_ref()?;
        let mut o = json!({"event": "browser", "pane": pane, "url": page.url, "address": b.failure.as_ref().map_or(&page.url, |f| &f.address),
            "title": b.title, "loading": b.loading, "progress": b.progress, "can_go_back": b.can_go_back, "can_go_forward": b.can_go_forward});
        if let Some(f) = &b.failure {
            o["failure"] = json!({"address": f.address, "message": f.message});
        }
        Some(o)
    }

    fn changed(&self, pane: &str) {
        if let Some(state) = self.state(pane) {
            self.emit(state);
        }
    }

    fn with_browser<R>(&self, pane: &str, f: impl FnOnce(&mut Page, &mut Browser) -> R) -> Option<R> {
        let mut pages = self.pages.borrow_mut();
        let page = pages.get_mut(pane)?;
        let mut browser = page.browser.take()?;
        let out = f(page, &mut browser);
        page.browser = Some(browser);
        Some(out)
    }

    /// `back`, `forward`, `reload`, `stop`, `clear_failure`, `open` (typed text), `opened` and
    /// `refused` (wheeld's answers to typed text), `home_is` (the pane's home in the layout) and `go_home`.
    pub fn browser(&self, pane: &str, action: &str, value: &Value) {
        let (Some(view), true) = (self.view(pane), self.is_browser(pane)) else { return };
        let text = |k: &str| value[k].as_str().unwrap_or_default().to_owned();
        match action {
            "back" => unsafe { drop(view.goBack()) },
            "forward" => unsafe { drop(view.goForward()) },
            "stop" => {
                self.settled(pane);
                unsafe { view.stopLoading() };
            }
            "reload" => self.reload_browser(pane),
            "clear_failure" => {
                self.with_browser(pane, |_, b| b.failure = None);
            }
            "open" => {
                let typed = text("text");
                self.log(format!("browser pane {pane} asking the daemon what typed text means, {} chars", typed.chars().count()));
                self.emit(json!({"event": "typed", "pane": pane, "text": typed}));
            }
            "opened" => self.opened(pane, &text("url")),
            "refused" => {
                let message = text("message");
                self.log(format!("browser pane {pane} typed text refused: {message}"));
                self.with_browser(pane, |_, b| b.failure = Some(Failure { address: text("text"), target: None, message }));
            }
            "home_is" => {
                self.with_browser(pane, |_, b| b.home = text("url"));
            }
            "go_home" => {
                if let Some(home) = self.with_browser(pane, |_, b| b.home.clone()) {
                    self.log(format!("browser pane {pane} going home to {home}"));
                    self.go(pane, &home);
                }
            }
            _ => {}
        }
        self.changed(pane);
    }

    /// wheeld read typed text as `url`, or an agent's `pane page` sent the browser there: it goes
    /// there even when it is already on it, as a browser does.
    fn opened(&self, pane: &str, url: &str) {
        self.log(format!("browser pane {pane} opening {url}"));
        self.go(pane, url);
    }

    fn go(&self, pane: &str, url: &str) {
        if let Some(page) = self.pages.borrow_mut().get_mut(pane) {
            page.url = url.to_owned();
        }
        if let Some(target) = url_of(url) {
            self.load(pane, &target);
        }
        self.changed(pane);
    }

    fn load(&self, pane: &str, target: &NSURL) {
        // A page on wheeld's machine's loopback loads under `wheel-loopback`.
        let mapped = self.with_browser(pane, |_, b| b.loopback.is_some()).unwrap_or(false).then(|| loopback::phone_page(&absolute(target))).flatten().and_then(|u| url_of(&u));
        let target = mapped.as_deref().unwrap_or(target);
        let Some(remote) = self.with_browser(pane, |page, b| {
            b.failure = None;
            page.status = None;
            b.own_load = Some(absolute(target));
            b.remote
        }) else {
            return;
        };
        let Some(view) = self.view(pane) else { return };
        if target.isFileURL() && remote {
            // The path is on wheeld's machine; a file of this Mac's at the same path is another file.
            let path = address_of(target);
            self.log(format!("browser pane {pane} refused file {path}: wheeld is on another machine"));
            let message = "This file is on the machine wheeld runs on, which this Mac can’t reach.".to_owned();
            self.with_browser(pane, |_, b| b.failure = Some(Failure { address: path, target: Some(absolute(target)), message }));
        } else if target.isFileURL() {
            // Its own folder only: a page's scripts read whatever the view may.
            let Some(folder) = target.URLByDeletingLastPathComponent() else { return };
            // A web content process keeps every folder it was let read, so one holding more than
            // this folder ends here and the load starts another.
            let path = folder_path(&folder);
            let wider = self.with_browser(pane, |_, b| holds_more(b.granted.replace(path.clone()).as_deref(), &path)).unwrap_or(false);
            if wider {
                self.end_process(&view);
            }
            unsafe { drop(view.loadFileURL_allowingReadAccessToURL(target, &folder)) };
        } else {
            unsafe { drop(view.loadRequest(&NSURLRequest::requestWithURL(target))) };
        }
    }

    /// Reload the page, or try the failed address again.
    fn reload_browser(&self, pane: &str) {
        let Some(view) = self.view(pane) else { return };
        let Some((failure, url)) = self.with_browser(pane, |page, b| (b.failure.as_ref().map(|f| f.target.clone()), page.url.clone())) else { return };
        match failure {
            // Text that was never an address has nothing to try again; the page behind it shows.
            Some(None) => {
                self.with_browser(pane, |_, b| b.failure = None);
            }
            Some(Some(target)) => {
                if let Some(target) = url_of(&target) {
                    self.load(pane, &target);
                }
            }
            None => match self.with_browser(pane, |_, b| b.waiting.as_ref().map(|w| w.entry.clone())).flatten() {
                Some(Some(entry)) => unsafe { drop(view.goToBackForwardListItem(&entry)) },
                Some(None) => self.go(pane, &url),
                None if !committed(&view) => self.go(pane, &url),
                None => {
                    self.log(format!("browser pane {pane} reloading"));
                    unsafe { drop(view.reload()) };
                }
            },
        }
    }

    fn started(&self, pane: &str) {
        let Some(view) = self.view(pane) else { return };
        if let Some(page) = self.pages.borrow_mut().get_mut(pane) {
            page.load.started();
        }
        self.with_browser(pane, |_, b| {
            b.download_asked = b.next_asked;
            // WebKit has made Back's or Forward's entry current already.
            let entry = if b.back_forward { unsafe { view.backForwardList().currentItem() } } else { None };
            b.waiting = Some(Waiting { entry });
        });
    }

    /// `pane`'s navigation committed, failed or was stopped.
    fn settled(&self, pane: &str) {
        self.with_browser(pane, |_, b| b.waiting = None);
    }

    /// `pane_reload`: a browser reloads the page it is on, a web pane its URL.
    pub fn reload(&self, pane: &str) -> bool {
        let Some(view) = self.view(pane) else { return false };
        if let Some(page) = self.pages.borrow_mut().get_mut(pane) {
            page.reloads += 1;
        }
        if self.is_browser(pane) {
            self.reload_browser(pane);
            self.changed(pane);
        } else if self.is_artifact(pane) {
            self.load_page(pane);
        } else {
            unsafe { drop(view.reload()) };
        }
        true
    }

    /// End `view`'s web content process for what it was let read; nothing was lost to load again.
    fn end_process(&self, view: &WKWebView) {
        self.ending.set(true);
        end_web_process(view);
        self.ending.set(false);
    }

    /// `pane`'s web content process ended. A page whose process ends again within 10 s of loading
    /// again this way ends it itself (out of memory, a crash on load), so it is left blank.
    fn content_ended(&self, pane: &str) {
        if self.ending.get() {
            return;
        }
        let again = self.pages.borrow().get(pane).and_then(|p| p.lost_at).is_some_and(|t| t.elapsed() < Duration::from_secs(10));
        if again {
            let line = format!("web pane {pane} stays blank: its web content process ended again within 10 s of reloading");
            eprintln!("wheel-gpui: {line}");
            self.log(line);
            if let Some(page) = self.pages.borrow_mut().get_mut(pane) {
                page.load.blank();
            }
            return;
        }
        if let Some(page) = self.pages.borrow_mut().get_mut(pane) {
            page.lost_at = Some(Instant::now());
        }
        self.settled(pane);
        self.lost(pane, "its web content process ended");
    }

    /// `pane`'s page stopped drawing because a WebKit process it drew through is gone: load it
    /// again, which starts the processes it needs, and say so once in the app's log.
    fn lost(&self, pane: &str, why: &str) {
        let line = format!("web pane {pane} reloads: {why}");
        eprintln!("wheel-gpui: {line}");
        self.log(line);
        self.reload(pane);
    }

    /// A browser's view changed a property its chrome shows.
    fn observed(&self, pane: &str) {
        let Some(view) = self.view(pane) else { return };
        let (url, title, loading, progress, back, forward) = unsafe {
            (view.URL().map(|u| loopback::mac_page(&absolute(&u))), view.title().map(|t| t.to_string()).unwrap_or_default(), view.isLoading(), view.estimatedProgress(), view.canGoBack(), view.canGoForward())
        };
        self.with_browser(pane, |page, b| {
            // The view moved to a new page: a load committed, a redirect, or an in-page navigation.
            if let Some(url) = url {
                page.url = url;
            }
            b.title = title;
            b.loading = loading;
            b.progress = progress;
            b.can_go_back = back;
            b.can_go_forward = forward;
        });
        self.changed(pane);
    }

    /// Everything a web view can show opens in a browser. A link to anything else (mail, an app's
    /// own scheme) goes to the view, which holds the allowed schemes, but only when the person
    /// clicked it in the page itself: a script, a redirect or a frame never gets to launch an app.
    fn allows(&self, pane: &str, action: &WKNavigationAction) -> bool {
        if self.is_artifact(pane) {
            return self.artifact_allows(pane, action);
        }
        if self.is_embedded(pane) {
            return embedded_allows((unsafe { action.request() }).URL().as_deref());
        }
        if !self.is_browser(pane) {
            return true;
        }
        let Some(target) = (unsafe { action.request() }).URL() else { return false };
        let scheme = target.scheme().map(|s| s.to_string().to_lowercase()).unwrap_or_default();
        let main = unsafe { action.targetFrame() }.is_none_or(|f: Retained<WKFrameInfo>| unsafe { f.isMainFrame() });
        let clicked = unsafe { action.navigationType() } == WKNavigationType::LinkActivated && main;
        if main {
            let address = absolute(&target);
            self.with_browser(pane, |_, b| b.next_asked = clicked || b.own_load.as_deref() == Some(address.as_str()));
        }
        // A page clicked with a key held may belong in the other place (`links.modifier`).
        if clicked && matches!(scheme.as_str(), "http" | "https") && platform::held_of(action) != Held::default() {
            self.link(pane, &target, action);
            return false;
        }
        if scheme == loopback::SCHEME && self.with_browser(pane, |_, b| b.loopback.is_some()).unwrap_or(false) {
            // A page from elsewhere may link to the loopback, but never post a form to it: the request
            // would reach the program there with no Origin to refuse it by. A loopback page may post to any loopback port.
            let method = (unsafe { action.request() }).HTTPMethod().map(|m| m.to_string()).unwrap_or_else(|| "GET".into());
            let source = source_page(action);
            if method != "GET" && !loopback::request_allowed(&absolute(&target), source.as_deref(), None, "GET") {
                self.log(format!("browser pane {pane} refused a {method} to the loopback from another site"));
                return false;
            }
            return true;
        }
        if matches!(scheme.as_str(), "http" | "https" | "file" | "about" | "data" | "blob") {
            return true;
        }
        if clicked {
            self.link(pane, &target, action);
        } else {
            self.log(format!("browser pane {pane} refused a {scheme}: navigation nobody clicked"));
        }
        false
    }

    /// An artifact page stays inside its pane's folder; a link the person clicked anywhere else
    /// opens where `links.open` says, and a frame may build its own inline document.
    fn artifact_allows(&self, pane: &str, action: &WKNavigationAction) -> bool {
        let Some(target) = (unsafe { action.request() }).URL() else { return false };
        let main = unsafe { action.targetFrame() }.is_none_or(|f: Retained<WKFrameInfo>| unsafe { f.isMainFrame() });
        let address = absolute(&target);
        let id = self.artifact_id(pane).unwrap_or_default();
        if artifact_page::allows_inline_frame(&address, main) || artifact_page::in_folder(&address, &id) {
            return true;
        }
        if unsafe { action.navigationType() } == WKNavigationType::LinkActivated {
            self.link(pane, &target, action);
        }
        false
    }

    /// Hand a link that leaves `pane`'s page to the view, which opens it where `links.open` says
    /// with the keys the click held.
    fn link(&self, pane: &str, target: &NSURL, action: &WKNavigationAction) {
        let url = absolute(target);
        self.log(format!("pane {pane} handing a link to the view: {url}"));
        self.emit(json!({"event": "link", "pane": pane, "url": url, "keys": platform::held_of(action)}));
    }

    /// A page a browser cannot show is a download, which a pane does not do: a web one the person
    /// clicked or the pane was sent to goes to the default browser, and any other says it cannot
    /// be shown rather than doing nothing.
    fn shows(&self, pane: &str, response: &WKNavigationResponse) -> bool {
        if !self.is_browser(pane) || !unsafe { response.isForMainFrame() } {
            return true;
        }
        let answer = unsafe { response.response() };
        let status = answer.downcast_ref::<NSHTTPURLResponse>().map(|h| h.statusCode());
        self.with_browser(pane, |page, _| page.status = status);
        let target = answer.URL();
        let (false, Some(target)) = (unsafe { response.canShowMIMEType() }, target) else { return true };
        let asked = self.with_browser(pane, |_, b| b.download_asked).unwrap_or(false);
        if target.isFileURL() || !asked {
            let path = address_of(&target);
            self.log(format!("browser pane {pane} cannot show {path}, {}", answer.MIMEType().map_or("no type".into(), |m| m.to_string())));
            let message = "A browser pane can’t show this kind of file.".to_owned();
            self.with_browser(pane, |_, b| b.failure = Some(Failure { address: path, target: Some(absolute(&target)), message }));
            self.changed(pane);
        } else {
            self.log(format!("browser pane {pane} handing a download to the default browser: {}", absolute(&target)));
            if !crate::is_hidden() {
                platform::open_url(&target);
            }
        }
        false
    }

    fn finished(&self, pane: &str) {
        let Some(view) = self.view(pane) else { return };
        let title = unsafe { view.title() }.map(|t| t.to_string()).unwrap_or_default();
        if let Some(page) = self.pages.borrow_mut().get_mut(pane) {
            page.loads.push(title.clone());
            page.load.finished();
            if page.browser.is_some() {
                let status = page.status.map_or("-".into(), |s| s.to_string());
                self.log(format!("browser pane {pane} loaded {}, status {status}, title \"{title}\"", page.url));
            }
        }
        self.emit(json!({"event": "loaded", "pane": pane}));
        let me = self.me.clone();
        let pane = pane.to_owned();
        evaluate_text(&view, "document.body ? document.body.innerText : ''", move |r| {
            if let (Some(me), Ok(text)) = (me.upgrade(), r)
                && let Some(page) = me.pages.borrow_mut().get_mut(&pane)
            {
                page.text = text;
            }
        });
    }

    fn failed(&self, pane: &str, error: &NSError, provisional: bool) {
        let (domain, code) = (error.domain().to_string(), error.code());
        // WebKit reports a video or audio file opened as the page this way: its own player took the load over.
        if domain == "WebKitErrorDomain" && code == 204 {
            return self.finished(pane);
        }
        // A load the person stopped, or replaced with another, is not a failure.
        let stopped = (domain == "NSURLErrorDomain" && code == -999) || (domain == "WebKitErrorDomain" && code == 102);
        if !stopped && let Some(page) = self.pages.borrow_mut().get_mut(pane) {
            page.failures += 1;
        }
        // Stopped with no other load taking its place: the page before it is still there.
        if stopped && self.view(pane).is_some_and(|v| !unsafe { v.isLoading() }) && let Some(page) = self.pages.borrow_mut().get_mut(pane) {
            page.load.finished();
        }
        if !self.is_browser(pane) {
            if provisional {
                self.errors.borrow_mut().push(error.localizedDescription().to_string());
            }
            if !stopped {
                self.emit(json!({"event": "loaded", "pane": pane}));
            }
            return;
        }
        if stopped {
            return;
        }
        let info = error.userInfo();
        let failing = info
            .objectForKey(&NSString::from_str("NSErrorFailingURLKey"))
            .and_then(|u| u.downcast::<NSURL>().ok())
            .or_else(|| info.objectForKey(&NSString::from_str("NSErrorFailingURLStringKey")).and_then(|s| s.downcast::<NSString>().ok()).and_then(|s| url_of(&s.to_string())));
        let url = self.pages.borrow().get(pane).map(|p| p.url.clone()).unwrap_or_default();
        let address = failing.as_deref().map_or_else(|| url.clone(), address_of);
        let description = error.localizedDescription().to_string();
        self.log(format!("browser pane {pane} failed to load {address}: {domain} {code} {description}"));
        // WebKit words a missing file as a server's 404, which a file has none of.
        let missing_file = failing.as_deref().is_some_and(|f| f.isFileURL()) && domain == "NSURLErrorDomain" && code == -1100;
        let message = if missing_file { "The file couldn’t be opened because there is no such file.".to_owned() } else { description };
        let target = Some(failing.as_deref().map_or(url, absolute));
        self.with_browser(pane, |_, b| b.failure = Some(Failure { address, target, message }));
        self.changed(pane);
    }

    /// A link that asks for a new window opens where `links.open` says: a browser pane has no
    /// tabs, so in Wheel it is the pane itself. A page of an artifact's own folder stays in its
    /// pane. A file opens in a browser pane only from a page that is itself a file, so a site's
    /// script cannot steer the pane onto the disk.
    fn new_window(&self, pane: &str, web: &WKWebView, configuration: &WKWebViewConfiguration, action: &WKNavigationAction, features: &WKWindowFeatures) -> Option<Retained<WKWebView>> {
        let request = unsafe { action.request() };
        if self.is_embedded(pane) {
            if embedded_allows(request.URL().as_deref()) {
                unsafe { drop(web.loadRequest(&request)) };
            }
            return None;
        }
        // A script's window on the Mac is a popup window; the phone has none and treats it as a link.
        #[cfg(target_os = "macos")]
        if self.is_browser(pane) && unsafe { action.navigationType() } != WKNavigationType::LinkActivated {
            return Some(self.open_popup(pane, configuration, features));
        }
        #[cfg(target_os = "ios")]
        let _ = (configuration, features);
        let Some(target) = request.URL() else { return None };
        let scheme = target.scheme().map(|s| s.to_string().to_lowercase()).unwrap_or_default();
        if self.is_artifact(pane) {
            let id = self.artifact_id(pane).unwrap_or_default();
            if artifact_page::in_folder(&absolute(&target), &id) {
                unsafe { drop(web.loadRequest(&request)) };
            } else if matches!(scheme.as_str(), "http" | "https") || unsafe { action.navigationType() } == WKNavigationType::LinkActivated {
                self.link(pane, &target, action);
            } else {
                self.log(format!("web pane {pane} refused a new window on a {scheme}: address"));
            }
            return None;
        }
        if target.isFileURL() {
            let from = unsafe { web.URL() };
            if !from.as_deref().is_some_and(NSURL::isFileURL) {
                self.log(format!("browser pane {pane} refused a new window on a file from {}", from.as_deref().map_or("?".into(), absolute)));
                return None;
            }
            self.load(pane, &target);
            self.changed(pane);
        } else if matches!(scheme.as_str(), "http" | "https") || unsafe { action.navigationType() } == WKNavigationType::LinkActivated {
            self.link(pane, &target, action);
        } else {
            self.log(format!("browser pane {pane} refused a new window on a {scheme}: address"));
        }
        None
    }

    #[cfg(target_os = "macos")]
    /// A window for a script's `window.open` in browser pane `pane`: the child view WebKit asked
    /// for, so the page keeps its opener and a sign-in popup can answer it.
    fn open_popup(&self, pane: &str, configuration: &WKWebViewConfiguration, features: &WKWindowFeatures) -> Retained<WKWebView> {
        let id = self.next_popup.get();
        self.next_popup.set(id + 1);
        let popup = popup::open(id, self.me.clone(), configuration, features, !crate::is_hidden());
        self.log(format!("browser pane {pane} opened a popup window {id}"));
        let view = popup.view();
        self.popups.borrow_mut().push(popup);
        view
    }

    #[cfg(target_os = "macos")]
    /// Closes popup `id`'s window, which then drops it.
    pub fn close_popup(&self, id: u64) {
        let window = self.popups.borrow().iter().find(|p| p.id == id).map(Popup::window);
        if let Some(window) = window {
            window.close();
        }
    }

    #[cfg(target_os = "macos")]
    /// Lets go of popup `id` after its window closed.
    pub fn drop_popup(&self, id: u64) {
        let popup = {
            let mut popups = self.popups.borrow_mut();
            popups.iter().position(|p| p.id == id).map(|i| popups.remove(i))
        };
        if let Some(popup) = popup {
            popup.release();
        }
    }

    #[cfg(target_os = "macos")]
    /// Titles popup `id`'s window with the page it finished loading.
    pub fn popup_titled(&self, id: u64, title: String) {
        if let Some(p) = self.popups.borrow().iter().find(|p| p.id == id) {
            popup::set_title(p, &title);
        }
    }

    /// A frame of `pane`'s page said it is there: `new` as its document starts, `shown` when Back
    /// restored it. The main frame's `new` drops the last page's frames.
    fn frame_heard(&self, pane: &str, message: &WKScriptMessage) {
        let (from, frame) = unsafe { (message.webView(), message.frameInfo()) };
        // A popup shares its opener's handlers; only the pane's own view speaks for the pane.
        if from.is_none() || from != self.view(pane) {
            return;
        }
        let new = unsafe { message.body() }.downcast_ref::<NSString>().is_some_and(|s| s.to_string() == "new");
        let address = unsafe { frame.request().URL() }.and_then(|u| u.absoluteString()).map(|u| loopback::mac_page(&u.to_string()));
        let mut pages = self.pages.borrow_mut();
        let Some(page) = pages.get_mut(pane) else { return };
        if unsafe { frame.isMainFrame() } {
            if new {
                page.subframes.clear();
            }
        } else if let Some(address) = address {
            page.subframes.retain(|(seen, _)| *seen != address);
            page.subframes.push((address, frame));
        }
    }

    /// One message from the console script: `reset` for a page load, else a console entry.
    fn console(&self, pane: &str, body: &AnyObject) {
        let Some(text) = json_text(Some(body)) else { return };
        let Ok(body) = serde_json::from_str::<Value>(&text) else { return };
        if body["reset"] == true {
            self.emit(json!({"event": "console", "pane": pane, "reset": true, "entries": []}));
            return;
        }
        let (Some(level), Some(text), Some(time)) = (body["level"].as_str(), body["text"].as_str(), body["time"].as_f64()) else { return };
        let mut entry = json!({"time": time as u64, "level": level, "text": text});
        if let Some(url) = body["url"].as_str() {
            // A script on the loopback is named by the page it stands for.
            entry["url"] = json!(loopback::mac_page(url));
        }
        if let Some(line) = body["line"].as_f64() {
            entry["line"] = json!(line as u32);
        }
        self.emit(json!({"event": "console", "pane": pane, "reset": false, "entries": [entry]}));
    }

    /// Whether `action` moves a browser pane to a file: page whose folder is narrower than what the
    /// web content process was let read: WebKit keeps that for the page's own links, and a history
    /// entry is let read its folder before the app is asked. If so, the process ends and the
    /// navigation is made again in a new one, so `action` itself must be cancelled.
    #[cfg(target_os = "macos")]
    fn reads_wider(&self, pane: &str, action: &WKNavigationAction) -> bool {
        // A new window's navigation has no frame; the one that loads it in the pane goes through `load`.
        if !self.is_browser(pane) || !unsafe { action.targetFrame() }.is_some_and(|f: Retained<WKFrameInfo>| unsafe { f.isMainFrame() }) {
            return false;
        }
        let Some(target) = (unsafe { action.request() }).URL().filter(|u| u.isFileURL()) else { return false };
        let Some(folder) = target.URLByDeletingLastPathComponent() else { return false };
        let path = folder_path(&folder);
        let wider = self.with_browser(pane, |_, b| {
            let wider = holds_more(b.granted.as_deref(), &path);
            if !wider {
                b.granted = Some(path.clone());
            }
            wider
        });
        let (Some(true), Some(view)) = (wider, self.view(pane)) else { return false };
        // A history entry is gone to again, which keeps Back and Forward; WebKit has made it current already.
        let entry = matches!(unsafe { action.navigationType() }, WKNavigationType::BackForward | WKNavigationType::Reload)
            .then(|| unsafe { view.backForwardList().currentItem() })
            .flatten()
            .filter(|i| absolute(&*unsafe { i.URL() }) == absolute(&target));
        let (me, pane) = (self.me.clone(), pane.to_owned());
        let again = RcBlock::new(move || {
            let Some(p) = me.upgrade() else { return };
            match &entry {
                Some(entry) => {
                    p.with_browser(&pane, |_, b| b.granted = Some(path.clone()));
                    p.end_process(&view);
                    unsafe { drop(view.goToBackForwardListItem(entry)) };
                }
                None => p.load(&pane, &target),
            }
        });
        // Not from inside WebKit's question: ending the process there drops what comes next.
        unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&again) };
        true
    }

    /// Make the scripts the page `action` loads in its main frame starts with, then `allow` it: the
    /// console relay, and on the loopback a `document.cookie` from the store, which WebKit gives a
    /// custom scheme none of. Who started a loopback navigation, the browser or a page, decides the
    /// `SameSite` of its cookies. Anything but a loopback browser's main frame is allowed at once.
    fn prepare(&self, pane: &str, action: &WKNavigationAction, allow: impl FnOnce() + 'static) {
        let main = unsafe { action.targetFrame() }.is_none_or(|f: Retained<WKFrameInfo>| unsafe { f.isMainFrame() });
        let (Some(scheme), Some(url), true) = (self.with_browser(pane, |_, b| b.loopback.clone()).flatten(), (unsafe { action.request() }).URL().map(|u| absolute(&u)), main) else {
            return allow();
        };
        if url.starts_with(&format!("{}:", loopback::SCHEME)) {
            let own = self.with_browser(pane, |_, b| b.own_load.as_deref() == Some(url.as_str())).unwrap_or(false);
            let by_browser = own || matches!(unsafe { action.navigationType() }, WKNavigationType::BackForward | WKNavigationType::Reload);
            let from = (!by_browser).then(|| source_page(action)).flatten();
            scheme.navigation(&url, from.as_deref());
        }
        self.with_browser(pane, |_, b| {
            if b.own_load.as_deref() == Some(url.as_str()) {
                b.own_load = None;
            }
        });
        self.make_scripts(pane, &url, allow);
    }

    /// Replace the page's scripts with those a page at `url` starts with, then run `done`.
    fn make_scripts(&self, pane: &str, url: &str, done: impl FnOnce() + 'static) {
        let Some((view, generation)) = self.view(pane).zip(self.with_browser(pane, |_, b| {
            b.scripts += 1;
            b.scripts
        })) else {
            return done();
        };
        let store = unsafe { view.configuration().websiteDataStore() };
        let me = self.me.clone();
        let pane = pane.to_owned();
        let install = move |cookies: Option<Vec<(String, String)>>| {
            let current = me.upgrade().and_then(|p| p.with_browser(&pane, |_, b| b.scripts)) == Some(generation);
            if current {
                let mtm = main_thread();
                let controller = unsafe { view.configuration().userContentController() };
                let script = |source: &str, all: bool| unsafe {
                    WKUserScript::initWithSource_injectionTime_forMainFrameOnly(WKUserScript::alloc(mtm), &NSString::from_str(source), WKUserScriptInjectionTime::AtDocumentStart, !all)
                };
                unsafe {
                    controller.removeAllUserScripts();
                    controller.addUserScript(&script(&console_script(), true));
                    controller.addUserScript(&script(&sound_script(), true));
                    controller.addUserScript(&script(&frames_script(), true));
                    if let Some(cookies) = cookies {
                        controller.addUserScript(&script(&cookie_jar::script(&cookies), false));
                    }
                }
            }
            done();
        };
        if url.starts_with(&format!("{}:", loopback::SCHEME)) {
            return cookie_jar::script_cookies(&store, &loopback::mac_page(url), move |c| install(Some(c)));
        }
        install(None);
    }

    /// Make the scripts a document at `url` starts with from the store as it is now, then run `done`.
    pub(crate) fn scripts_for(&self, pane: &str, url: &str, done: impl FnOnce() + 'static) {
        self.make_scripts(pane, url, done);
    }

    /// The store's cookies changed (an answer set one, or the page wrote one): the page in view and
    /// the next one it loads read the store's.
    pub(crate) fn cookies_changed(&self, pane: &str) {
        let Some(view) = self.view(pane) else { return };
        let Some(url) = (unsafe { view.URL() }).map(|u| absolute(&u)).filter(|u| u.starts_with(&format!("{}:", loopback::SCHEME))) else { return };
        let store = unsafe { view.configuration().websiteDataStore() };
        let me = self.me.clone();
        let pane = pane.to_owned();
        cookie_jar::script_cookies(&store, &loopback::mac_page(&url), move |cookies| {
            evaluate(&view, &cookie_jar::refresh_script(&cookies), |_| {});
            if let Some(p) = me.upgrade() {
                p.make_scripts(&pane, &url, || {});
            }
        });
    }

    /// The loopback page set `document.cookie = line`: keep it in the store, where the scheme's next request finds it.
    fn page_set_cookie(&self, pane: &str, line: &str) {
        let Some(view) = self.view(pane) else { return };
        let Some(url) = (unsafe { view.URL() }).map(|u| absolute(&u)).filter(|u| u.starts_with(&format!("{}:", loopback::SCHEME))) else { return };
        let store = unsafe { view.configuration().websiteDataStore() };
        let me = self.me.clone();
        let pane = pane.to_owned();
        cookie_jar::keep_script(store, &loopback::mac_page(&url), line, move || {
            if let Some(p) = me.upgrade() {
                p.cookies_changed(&pane);
            }
        });
    }

    /// `inspect_pane` `id` on a browser's page, answered with a frame: `where` reads the page it is
    /// on, `open` sends it to a page, and `eval`, `dom`, `shot`, `composite`, `record` and
    /// `record-composite` run in the page; the pictures and movies are taken with the page held
    /// visible (`Capture::hold`). `eval` also runs in a web pane's page, for the debug server's `/web/eval`.
    pub fn inspect(&self, id: u64, pane: &str, action: &str, arg: Option<&str>) {
        let me = self.me.clone();
        let answer = move |answer: Answer| {
            if let Some(me) = me.upgrade() {
                me.answer(answer);
            }
        };
        let text = move |text: String| Answer::Inspected { id, text };
        let refused = move |message: String| Answer::Refused { id, message };
        let (Some(view), true) = (self.view(pane), action == "eval" || self.is_browser(pane)) else { return answer(refused("not shown".into())) };
        match action {
            "eval_frame" => {
                let fields: Value = serde_json::from_str(arg.unwrap_or_default()).unwrap_or_default();
                let (Some(wanted), Some(script)) = (fields["frame"].as_str(), fields["script"].as_str()) else {
                    return answer(refused("eval_frame needs a frame address and a script".into()));
                };
                let found = self.pages.borrow().get(pane).map(|p| p.subframes.clone()).unwrap_or_default();
                let Some((named, frame)) = found.iter().rfind(|(address, _)| address.starts_with(wanted)) else {
                    let seen: Vec<&str> = found.iter().map(|(address, _)| address.as_str()).collect();
                    let seen = if seen.is_empty() { "none".to_owned() } else { seen.join(", ") };
                    return answer(refused(format!("no frame's address starts with {wanted}; the page's frames: {seen}")));
                };
                let (wanted, script, named) = (wanted.to_owned(), script.to_owned(), named.clone());
                let (page, inner) = (view.clone(), frame.clone());
                // A frame that moved on keeps its handle, so ask the document where it is now.
                evaluate_in(&view, frame, "location.href", move |r| {
                    let now = r.ok().flatten().and_then(|v| v.downcast::<NSString>().ok()).map(|s| loopback::mac_page(&s.to_string()));
                    if !now.is_some_and(|now| now.starts_with(&wanted)) {
                        return answer(refused(format!("the frame at {named} has moved to another address")));
                    }
                    evaluate_in(&page, &inner, &script, move |r| {
                        answer(match r {
                            Ok(value) => json_text(value.as_deref()).map_or_else(|| refused("the result is not JSON".into()), text),
                            Err(message) => refused(message),
                        });
                    });
                });
            }
            "where" => {
                let pages = self.pages.borrow();
                let (url, title) = pages.get(pane).map(|p| (p.url.clone(), p.browser.as_ref().map(|b| b.title.clone()).unwrap_or_default())).unwrap_or_default();
                drop(pages);
                answer(text(format!("{{\"title\":{},\"url\":{}}}", literal(&title), literal(&url))));
            }
            "open" => match arg.filter(|a| !a.is_empty()) {
                Some(page) => {
                    self.opened(pane, page);
                    answer(text(String::new()));
                }
                None => answer(refused("open needs a page".into())),
            },
            "eval" => evaluate(&view, arg.unwrap_or_default(), move |r| {
                answer(match r {
                    Ok(value) => json_text(value.as_deref()).map_or_else(|| refused("the result is not JSON".into()), text),
                    Err(message) => refused(message),
                });
            }),
            "dom" => {
                let selector = arg.map(literal).unwrap_or_else(|| "null".into());
                let script = format!(
                    "(function (selector) {{ if (selector === null) return \"ok:\" + document.documentElement.outerHTML; var found = document.querySelectorAll(selector); if (!found.length) return \"none\"; return \"ok:\" + Array.prototype.map.call(found, function (e) {{ return e.outerHTML; }}).join(\"\\n\"); }})({selector})"
                );
                let wanted = arg.unwrap_or_default().to_owned();
                evaluate_text(&view, &script, move |r| {
                    answer(match r {
                        Ok(Some(reply)) => reply.strip_prefix("ok:").map_or_else(|| refused(format!("no element matches {wanted}")), |html| text(html.to_owned())),
                        Ok(None) => refused("the page returned no HTML".into()),
                        Err(message) => refused(message),
                    });
                });
            }
            "shot" => {
                let selector = arg.unwrap_or_default().to_owned();
                let script = format!(
                    "(function (selector) {{ var el = document.querySelector(selector); if (!el) return \"none\"; el.scrollIntoView({{ block: \"nearest\", inline: \"nearest\" }}); var r = el.getBoundingClientRect(); return JSON.stringify([r.x, r.y, r.width, r.height]); }})({})",
                    literal(&selector)
                );
                let view2 = view.clone();
                self.held(&view, move |hold| evaluate_text(&view2.clone(), &script, move |r| {
                    let found = match r {
                        Err(message) => return answer(refused(message)),
                        Ok(found) => found.filter(|t| t != "none"),
                    };
                    let Some(found) = found else { return answer(refused(format!("no element matches {selector}"))) };
                    let Ok([x, y, w, h]) = serde_json::from_str::<[f64; 4]>(&found) else {
                        return answer(refused(format!("the page gave no box for {selector}: {found}")));
                    };
                    let b = view2.bounds();
                    let (x0, y0, x1, y1) = (x.max(0.), y.max(0.), (x + w).min(b.size.width), (y + h).min(b.size.height));
                    if x1 - x0 < 1. || y1 - y0 < 1. {
                        return answer(refused(format!("{selector} has no visible area in the pane")));
                    }
                    let c = unsafe { WKSnapshotConfiguration::new(main_thread()) };
                    unsafe { c.setRect(NSRect::new(NSPoint::new(x0, y0), NSSize::new(x1 - x0, y1 - y0))) };
                    snapshot_image(&view2, Some(&c), move |r| {
                        answer(match r.and_then(|i| platform::image_png(&i).ok_or_else(|| "the drawing could not be encoded as a PNG".to_owned())) {
                            Ok(png) => Answer::Rendered { id, png },
                            Err(message) => refused(message),
                        });
                        drop(hold);
                    });
                }));
            }
            "record" | "record-composite" => match (arg.and_then(|a| a.parse::<f64>().ok()).filter(|s| *s > 0.), self.capture) {
                (Some(seconds), Some(capture)) => {
                    let composite = action == "record-composite";
                    let filmed = view.clone();
                    self.held(&view, move |hold| after_next_frame(&filmed.clone(), move || {
                        (capture.record)(&filmed, seconds, composite, Box::new(move |r: Result<Film, String>| {
                            drop(hold);
                            answer(match r {
                                Ok(film) => Answer::Recorded { id, movie: film.movie, frames: film.frames, millis: film.millis },
                                Err(message) => refused(format!("recording failed: {message}")),
                            });
                        }));
                    }));
                }
                (Some(_), None) => answer(refused("recording is not on this device".into())),
                (None, _) => answer(refused("record needs a number of seconds".into())),
            },
            "composite" => match self.capture {
                Some(capture) => {
                    let pictured = view.clone();
                    self.held(&view, move |hold| after_next_frame(&pictured.clone(), move || {
                        let png = (capture.composite)(&pictured);
                        drop(hold);
                        answer(match png {
                            Ok(png) => Answer::Rendered { id, png },
                            Err(message) => refused(message),
                        });
                    }));
                }
                None => answer(refused("composite pictures are not on this device".into())),
            },
            // Held visible while it is read or driven, so a page no window shows lays out and runs.
            "observe" => {
                let seen = view.clone();
                self.held(&view, move |hold| evaluate_text(&seen, &drive("observe()"), move |r| {
                    answer(match r {
                        Ok(Some(json)) => text(json),
                        Ok(None) => refused("the page returned no snapshot".into()),
                        Err(message) => refused(message),
                    });
                    drop(hold);
                }));
            }
            "click" | "type" | "set" | "key" | "scroll" => {
                let request: Value = arg.and_then(|a| serde_json::from_str(a).ok()).unwrap_or(Value::Null);
                let (action, driven) = (action.to_owned(), view.clone());
                self.held(&view, move |hold| platform::act(&action, request, driven, Box::new(move |r| {
                    answer(match r {
                        Ok(detail) => text(detail),
                        Err(message) => refused(message),
                    });
                    drop(hold);
                })));
            }
            other => answer(refused(format!("unknown inspect op {other}"))),
        }
    }

    /// `render_pane` `id` of the WKWebView `view` (a browser's, a web pane's or an artifact page's), answered with a frame.
    pub fn render(&self, id: u64, view: &WKWebView, full: bool) {
        let me = self.me.clone();
        let shown = view.retain();
        self.held(view, move |hold| shot_page(&shown, full, move |r| {
            drop(hold);
            let Some(me) = me.upgrade() else { return };
            me.answer(match r {
                Ok(png) => Answer::Rendered { id, png },
                Err(message) => Answer::Refused { id, message },
            });
        }));
    }

    /// Run `then` with the page held visible (`Capture::hold`), or at once where nothing holds one.
    fn held(&self, view: &WKWebView, then: impl FnOnce(Hold) + 'static) {
        match self.capture {
            Some(capture) => (capture.hold)(view, Box::new(then)),
            None => then(Box::new(())),
        }
    }

    /// The check's snapshot of WKWebView `view` in `pane`, written to `<directory>/<pane>-web.png`
    /// (an embed's key with each `/` of its node id as `_`).
    pub fn snapshot_to(&self, pane: &str, view: &WKWebView, directory: &str) {
        let path = format!("{directory}/{}-web.png", pane.replace('/', "_"));
        let blank = unsafe { view.URL() }.is_none_or(|u| absolute(&u) == "about:blank");
        if blank {
            // A view showing no page has nothing for WebKit to snapshot, and its snapshot can go unanswered: AppKit draws it instead.
            if let Some(png) = platform::cached_png(view) {
                let _ = std::fs::write(&path, png);
            }
            return;
        }
        self.waiting.borrow_mut().insert(pane.to_owned());
        let me = self.me.clone();
        let pane = pane.to_owned();
        snapshot_image(view, None, move |r| {
            let Some(me) = me.upgrade() else { return };
            match r {
                Ok(image) => {
                    if let Some(png) = platform::image_png(&image) {
                        let _ = std::fs::write(&path, png);
                    }
                }
                Err(message) => me.errors.borrow_mut().push(message),
            }
            me.waiting.borrow_mut().remove(&pane);
        });
    }

    pub fn clear_waiting(&self) {
        self.waiting.borrow_mut().clear();
    }

    /// Each page's entry for the pane host's `panes` status (what the check reads), and the window's
    /// own: the snapshots still waiting, the browsers' log lines and the pages' errors.
    pub fn report(&self, first_responder: Option<&Slot>) -> (Map<String, Value>, Value) {
        let pages = self.pages.borrow();
        let panes = pages
            .iter()
            .map(|(id, p)| {
                let focused = platform::focused(first_responder, &p.view);
                let mut entry = json!({"kind": if p.browser.is_some() { "browser" } else { "web" }, "focused": focused,
                    "view_identity": format!("{:p}", Retained::as_ptr(&p.view)), "url": p.url, "loads": p.loads, "failures": p.failures, "whole": p.load.whole() && p.status.is_none_or(|s| s < 400), "reloads": p.reloads,
                    "status": p.status, "text": p.text.clone().unwrap_or_default(),
                    "web_pid": platform::process_id(&p.view, false), "gpu_pid": platform::process_id(&p.view, true)});
                if let Some(a) = &p.artifact {
                    entry["store"] = json!(a.store);
                    entry["page"] = json!(a.id);
                }
                if p.embedded {
                    entry["embedded"] = json!(true);
                }
                if let Some(b) = &p.browser {
                    entry["title"] = json!(b.title);
                    entry["loading"] = json!(b.loading);
                    entry["can_go_back"] = json!(b.can_go_back);
                    entry["can_go_forward"] = json!(b.can_go_forward);
                    entry["failure"] = b.failure.as_ref().map_or(Value::Null, |f| json!({"address": f.address, "message": f.message}));
                }
                (id.clone(), entry)
            })
            .collect();
        let waiting: Vec<String> = self.waiting.borrow().iter().cloned().collect();
        let window = json!({"snapshots_pending": waiting.len(), "snapshots_waiting": waiting, "logs": self.logs.borrow().iter().collect::<Vec<_>>(), "errors": *self.errors.borrow()});
        (panes, window)
    }
}

fn use_store(configuration: &WKWebViewConfiguration, id: &str) {
    // Falling back to the default store would share it with every wheeld.
    let id = NSUUID::from_string(&NSString::from_str(id)).expect("a store id is a UUID");
    unsafe { configuration.setWebsiteDataStore(&WKWebsiteDataStore::dataStoreForIdentifier(&id, main_thread())) };
}

/// Give a paired wheeld's web view that wheeld's own cookies and site data; the local one's stay in
/// the default store.
fn keep_apart(configuration: &WKWebViewConfiguration, server: Option<&str>) {
    if let Some(server) = server {
        use_store(configuration, &artifact_page::site_store_id(server));
    }
}

/// A page opens a window only from a click or a key the person pressed, never on its own, so a
/// script cannot keep sending the system browser pages (`links.open = os`).
fn no_popups_unasked(configuration: &WKWebViewConfiguration) {
    unsafe { configuration.preferences().setJavaScriptCanOpenWindowsAutomatically(false) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_quiet_only_while_its_web_audio_sends_silence() {
        assert!(sound_script().contains("messageHandlers.wheelSound"));
        let mut frames = BTreeMap::new();
        assert!(!silent(&frames), "a page with no web audio is WebKit's to judge");
        heard_level(&mut frames, "a", "quiet");
        assert!(silent(&frames));
        heard_level(&mut frames, "b", "loud");
        assert!(!silent(&frames), "one loud frame is enough");
        heard_level(&mut frames, "b", "none");
        assert!(silent(&frames));
        heard_level(&mut frames, "c", "new");
        assert!(!silent(&frames));
    }

    #[test]
    fn the_console_script_is_read_out_of_the_swift_source() {
        let script = console_script();
        assert!(script.starts_with("(function () {\n  if (window.__wheelConsole) return;"), "{script}");
        assert!(script.ends_with("})();"), "{script}");
        assert!(script.contains("window.webkit.messageHandlers.wheelConsole.postMessage(message)"));
        // The Swift literal's closing-delimiter indentation is gone: the outermost lines start at column 0.
        assert_eq!((script.lines().next(), script.lines().last()), (Some("(function () {"), Some("})();")), "{script}");
    }

    #[test]
    fn an_embedded_page_goes_only_to_web_and_about() {
        assert!(embedded_scheme("http") && embedded_scheme("HTTPS") && embedded_scheme("about"));
        assert!(!embedded_scheme("file") && !embedded_scheme("wheel-page") && !embedded_scheme("mailto"));
    }

    #[test]
    fn literals_quote_as_javascript() {
        assert_eq!(literal("a\"b\n"), "\"a\\\"b\\n\"");
    }
}
