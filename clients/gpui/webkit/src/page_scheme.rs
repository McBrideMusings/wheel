//! The `wheel-page` scheme an artifact's page is opened under (ADR-0048): each request the page
//! makes is fetched from wheeld with the token in a header, for the pane's own folder only, and
//! handed to WebKit as the scheme task's answer. The page's origin is the scheme and a fixed host,
//! so its storage stays with it when wheeld comes back on another port. A request goes over the
//! same connection the app's socket makes (`Daemon::send`): plain on this machine, TLS trusting
//! only the pinned certificate to another, which URLSession's App Transport Security would refuse.
//! Made for a browser, it answers `wheel-loopback` instead (ADR-0005): a page on wheeld's machine's
//! loopback, fetched from wheeld's `/loopback/<port>/`, with the cookies and the cross-origin checks
//! WebKit applies to no custom scheme (`cookie_jar`, `loopback`).
use crate::main_thread;
use dispatch2::DispatchQueue;
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadOnly, Message as _, define_class, msg_send,
    rc::{Retained, Weak as ObjcWeak},
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_foundation::{NSData, NSDictionary, NSError, NSHTTPURLResponse, NSInputStream, NSString, NSURL};
use crate::platform::WKWebView;
use objc2_web_kit::{WKURLSchemeHandler, WKURLSchemeTask, WKWebsiteDataStore};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::Weak,
};
use wheel_gpui_core::{
    artifact_page,
    loopback::{self, cookies::Context},
    native::Daemon,
    read_ahead,
};
use wheel_proto::fetch::{PageRequest, Stop, Stopped, Streamed};

use crate::pages::Pages;

/// Page requests in flight across every pane: a page opens one connection per file. The event
/// streams never count, since they stay open.
const LIMIT: usize = 4;

type Task = Retained<ProtocolObject<dyn WKURLSchemeTask>>;

/// The requests let through and the ones waiting their turn, shared by every pane.
struct Gate {
    free: usize,
    waiting: VecDeque<(ObjcWeak<PageScheme>, usize)>,
}
thread_local! {
    static GATE: RefCell<Gate> = const { RefCell::new(Gate { free: LIMIT, waiting: VecDeque::new() }) };
    /// Every live handler by its id, which a fetch's events carry back to the main queue.
    static SCHEMES: RefCell<HashMap<usize, ObjcWeak<PageScheme>>> = RefCell::default();
}
static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
/// Each request's serial: WebKit may start a new task at a stopped one's address, and a late event of the old fetch must not reach it.
static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Hand the place a finished request held to the next one still waiting, or free it.
fn leave() {
    loop {
        let next = GATE.with_borrow_mut(|g| {
            let next = g.waiting.pop_front();
            if next.is_none() {
                g.free += 1;
            }
            next
        });
        let Some((handler, key)) = next else { return };
        if handler.load().is_some_and(|h| h.begin(key)) {
            return;
        }
    }
}

/// What a page puts in `Accept` for a response that never ends (`.wheel/stream.js`).
const LIVE_STREAM: &str = "application/vnd.wheel.stream";

/// Whether an answer is an event stream.
fn events(answer: Option<&(u16, Vec<(String, String)>)>) -> bool {
    answer.is_some_and(|(_, headers)| headers.iter().any(|(n, v)| n.eq_ignore_ascii_case("content-type") && v.starts_with("text/event-stream")))
}

/// One request the page made.
struct Request {
    task: Task,
    /// The page address WebKit asked for, the answer's URL.
    page: Retained<NSURL>,
    /// What goes to wheeld once the request has its turn.
    sent: PageRequest,
    serial: u64,
    /// A response that stays open (the page's event stream, or a live stream it asked for by `Accept`),
    /// handed over as it arrives and never gated.
    streaming: bool,
    /// The main frame's document, whose status the pane reports.
    document: bool,
    /// The page's load it is part of, for a request that ends.
    load: Option<u64>,
    /// Ends the fetch, once started; a gated one holds a place until it ends.
    fetch: Option<Stop>,
    /// wheeld's status and headers, once they came.
    answer: Option<(u16, Vec<(String, String)>)>,
    /// A loopback page's request to another origin: its page origin and the same as the page's machine names it.
    cors: Option<(String, String)>,
    /// What its hops need beyond the request: the cross-origin checks and the cookies.
    plan: Plan,
    /// A loopback document is handed to WebKit only once the page's `document.cookie` script is
    /// made from the store as its answer left it; until then its end waits here.
    scripts_ready: bool,
    held_end: Option<Option<Failure>>,
    /// A whole body held until it ends, or an event stream's bytes after its last newline.
    held: Vec<u8>,
}

pub struct SchemeIvars {
    id: usize,
    /// The pane or embed whose page this is, as `Pages` keys it.
    pane: String,
    /// The page's folder: `/artifacts/<folder>/` is all it may reach.
    folder: String,
    /// The wheeld the page is read from.
    daemon: Daemon,
    pages: Weak<Pages>,
    requests: RefCell<HashMap<usize, Request>>,
    /// `close` ran: the web view is going away, and a request it still starts is refused.
    closed: Cell<bool>,
    /// A browser's handler of `wheel-loopback`, rather than an artifact's of `wheel-page`.
    loopback: bool,
    /// The web view's store, where a loopback page's cookies live.
    store: RefCell<Option<Retained<WKWebsiteDataStore>>>,
    /// The validators of the last answer for each loopback page, to tell the headers WebKit adds
    /// when it revalidates one (`loopback::page_headers`) from the page's own.
    validators: RefCell<HashMap<String, loopback::Validators>>,
    /// The page that started each loopback navigation the browser itself did not, for its cookies' `SameSite`.
    initiators: RefCell<HashMap<String, Option<String>>>,
}

define_class!(
    /// One artifact pane's `wheel-page` handler.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WheelPageScheme"]
    #[ivars = SchemeIvars]
    pub struct PageScheme;

    unsafe impl NSObjectProtocol for PageScheme {}

    unsafe impl WKURLSchemeHandler for PageScheme {
        #[unsafe(method(webView:startURLSchemeTask:))]
        fn start_task(&self, web: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
            if self.ivars().loopback && self.ivars().store.borrow().is_none() {
                *self.ivars().store.borrow_mut() = Some(unsafe { web.configuration().websiteDataStore() });
            }
            self.start(task);
        }

        #[unsafe(method(webView:stopURLSchemeTask:))]
        fn stop_task(&self, _web: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
            self.stop(key_of(task));
        }
    }
);

/// What a fetch thread hands back to the main queue for request `key` (serial `serial`) of handler `id`.
enum Event {
    Streamed(Streamed),
    Ended(Option<Failure>),
}

/// Why a request got no answer.
enum Failure {
    /// wheeld or the program behind it could not be reached.
    Unreached(String),
    /// The cross-origin checks refused it.
    Refused(String),
}

/// A request to another origin than its page's, held to the cross-origin checks on every hop:
/// the page's origin as its machine names it, whether it asked for credentials, and the headers it set.
#[derive(Clone, Default)]
struct Cross {
    origin: String,
    credentials: bool,
    headers: Vec<(String, String)>,
}

/// What a request's hops need beyond the request itself.
#[derive(Clone, Default)]
struct Plan {
    /// The loopback page address the request was made for.
    page: String,
    cross: Option<Cross>,
    /// The `SameSite` context its cookies go in; none when it carries and keeps none.
    jar: Option<Context>,
}

/// Run `ask` on the main queue with handler `id` and wait for what it hands back; none when the
/// handler is gone. The main thread never waits on a fetch thread, so this cannot deadlock.
fn on_main<T: Send + 'static>(id: usize, ask: impl FnOnce(&PageScheme, Box<dyn FnOnce(T)>) + Send + 'static) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    DispatchQueue::main().exec_async(move || {
        let Some(h) = SCHEMES.with_borrow(|m| m.get(&id).and_then(ObjcWeak::load)) else { return };
        ask(&h, Box::new(move |t| drop(tx.send(t))));
    });
    rx.recv().ok()
}

fn value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// Where a redirect answer sends the request next, as a request target on the same wheeld: a
/// redirect elsewhere goes to WebKit as it came.
fn redirected(ws: &str, target: &str, status: u16, headers: &[(String, String)]) -> Option<String> {
    if ![301, 302, 303, 307, 308].contains(&status) {
        return None;
    }
    let mut base = url::Url::parse(ws).ok()?;
    let scheme = if base.scheme() == "wss" { "https" } else { "http" };
    base.set_scheme(scheme).ok()?;
    let from = base.join(target).ok()?;
    let to = from.join(value(headers, "location")?).ok()?;
    if to.scheme() != from.scheme() || to.host_str() != from.host_str() || to.port_or_known_default() != from.port_or_known_default() {
        return None;
    }
    Some(match to.query() {
        Some(q) => format!("{}?{q}", to.path()),
        None => to.path().to_owned(),
    })
}

/// The page on wheeld's machine a hop to `target` (a `/loopback/<port>/…` path) stands for.
fn mac_page_of(plan: &Plan, target: &str) -> Option<String> {
    loopback::mac_page_of(&plan.page, &format!("http://wheeld{target}"))
}

/// The cookies a hop to `target` carries, from the web view's store.
fn cookie_header(id: usize, plan: &Plan, target: &str) -> Option<String> {
    let (page, context) = (mac_page_of(plan, target)?, plan.jar?);
    on_main(id, move |h, done| match h.ivars().store.borrow().clone() {
        Some(store) => crate::cookie_jar::header(store, &page, context, done),
        None => done(None),
    })
    .flatten()
}

/// Keep the cookies an answer to a hop to `target` set.
fn keep_cookies(id: usize, plan: &Plan, target: &str, headers: &[(String, String)]) {
    let lines: Vec<String> = headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case("set-cookie")).map(|(_, v)| v.clone()).collect();
    let (true, Some(page), Some(_)) = (!lines.is_empty(), mac_page_of(plan, target), plan.jar) else { return };
    on_main(id, move |h, done| match h.ivars().store.borrow().clone() {
        Some(store) => crate::cookie_jar::keep(store, &page, lines, move || done(())),
        None => done(()),
    });
}

/// Send `next` and every hop it takes, handing request `key` its answer as it comes: a preflight
/// first where the cross-origin checks want one (WebKit sends none for a custom scheme), each
/// redirect to the same wheeld followed after the checks pass it, and each hop carrying the
/// store's cookies and keeping the ones it is sent, as a browser does.
fn fetch(id: usize, key: usize, serial: u64, daemon: &Daemon, mut next: PageRequest, plan: Plan, stopped: &Stopped) -> Result<(), Failure> {
    let mut cross = plan.cross.clone();
    for _ in 0..6 {
        if let Some(c) = &cross
            && loopback::needs_preflight(&next.method, &c.headers)
        {
            let mut headers = loopback::preflight_headers(&next.method, &c.headers);
            headers.push(("Accept".into(), "*/*".into()));
            for name in [loopback::ORIGIN_HEADER, loopback::HOST_HEADER] {
                if let Some(v) = value(&next.headers, name) {
                    headers.push((name.into(), v.into()));
                }
            }
            let preflight = PageRequest { method: "OPTIONS".into(), target: next.target.clone(), headers, body: vec![] };
            let mut answer = None;
            daemon.send(preflight, stopped, |s| {
                if let Streamed::Head { status, headers } = s {
                    answer = Some((status, headers));
                }
            })
            .map_err(Failure::Unreached)?;
            let Some((status, headers)) = answer else { return Ok(()) };
            if let Some(why) = loopback::preflight_refusal(status, &headers, &c.origin, &next.method, &c.headers, c.credentials) {
                return Err(Failure::Refused(format!("refused by its preflight: {why}")));
            }
        }
        next.headers.retain(|(n, _)| !n.eq_ignore_ascii_case("cookie"));
        if let Some(cookies) = cookie_header(id, &plan, &next.target) {
            next.headers.push(("Cookie".into(), cookies));
        }
        let mut head = None;
        let mut onward = None;
        read_ahead::send(
            &daemon.ws,
            next.clone(),
            |s| match s {
                Streamed::Head { status, headers } => {
                    onward = redirected(&daemon.ws, &next.target, status, &headers);
                    if onward.is_none() {
                        keep_cookies(id, &plan, &next.target, &headers);
                        post(id, key, serial, Event::Streamed(Streamed::Head { status, headers: headers.clone() }));
                    }
                    head = Some((status, headers));
                }
                chunk if onward.is_none() => post(id, key, serial, Event::Streamed(chunk)),
                _ => {}
            },
            |request, on| daemon.send(request, stopped, on),
        )
        .map_err(Failure::Unreached)?;
        let (Some(to), Some((status, headers))) = (onward, head) else { return Ok(()) };
        keep_cookies(id, &plan, &next.target, &headers);
        if let Some(c) = &cross
            && let Some(why) = loopback::origin_refusal(&headers, &c.origin, c.credentials)
        {
            return Err(Failure::Refused(format!("refused at its redirect: {why}")));
        }
        next.target = to;
        if status == 303 || ((status == 301 || status == 302) && next.method == "POST") {
            next.method = "GET".into();
            next.body.clear();
            next.headers = loopback::without_body(&next.headers);
            if let Some(c) = cross.as_mut() {
                c.headers = loopback::without_body(&c.headers);
            }
        }
    }
    Err(Failure::Unreached("too many redirects".into()))
}

fn post(id: usize, key: usize, serial: u64, event: Event) {
    DispatchQueue::main().exec_async(move || {
        let Some(h) = SCHEMES.with_borrow(|m| m.get(&id).and_then(ObjcWeak::load)) else { return };
        match event {
            Event::Streamed(Streamed::Head { status, headers }) => h.answered(key, serial, status, headers),
            Event::Streamed(Streamed::Chunk(data)) => h.received(key, serial, &data),
            Event::Ended(failure) => h.completed(key, serial, failure),
        }
    });
}

fn key_of(task: &ProtocolObject<dyn WKURLSchemeTask>) -> usize {
    std::ptr::from_ref(task) as *const () as usize
}

/// Headers the page's own request carries that wheeld must not see: any `Origin` makes it refuse
/// the request as a browser's, the token goes in its own header, and the body must come
/// uncompressed, since nothing here inflates it.
const DROPPED: [&str; 9] = ["origin", "referer", "host", "cookie", "authorization", "accept-encoding", "content-length", "wheel-page-origin", "wheel-page-host"];

/// An `NSURLErrorDomain` error with `code` for a request refused here.
fn url_error(code: isize) -> Retained<NSError> {
    unsafe { NSError::errorWithDomain_code_userInfo(&NSString::from_str("NSURLErrorDomain"), code, None) }
}

/// The address without its query, so no log line holds a token or a page's parameters.
fn shown(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

/// A request body WebKit hands over as a stream.
fn drain(stream: &NSInputStream) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buffer = [0u8; 16384];
    stream.open();
    while stream.hasBytesAvailable() {
        let n = unsafe { stream.read_maxLength(std::ptr::NonNull::new(buffer.as_mut_ptr()).unwrap(), buffer.len()) };
        if n <= 0 {
            break;
        }
        out.extend_from_slice(&buffer[..n as usize]);
    }
    stream.close();
    out
}

impl PageScheme {
    pub fn new(pane: &str, folder: &str, daemon: Daemon, pages: Weak<Pages>) -> Retained<Self> {
        Self::made(pane, folder, daemon, pages, false)
    }

    /// A browser's handler of `wheel-loopback`, reaching wheeld's machine's loopback through `daemon`.
    pub fn loopback(pane: &str, daemon: Daemon, pages: Weak<Pages>) -> Retained<Self> {
        Self::made(pane, "", daemon, pages, true)
    }

    fn made(pane: &str, folder: &str, daemon: Daemon, pages: Weak<Pages>, loopback: bool) -> Retained<Self> {
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let this = main_thread().alloc::<Self>().set_ivars(SchemeIvars {
            id,
            pane: pane.to_owned(),
            folder: folder.to_owned(),
            daemon,
            pages,
            requests: RefCell::default(),
            closed: Cell::new(false),
            loopback,
            store: RefCell::default(),
            validators: RefCell::default(),
            initiators: RefCell::default(),
        });
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        SCHEMES.with_borrow_mut(|m| m.insert(id, ObjcWeak::from_retained(&this)));
        this
    }

    /// The main frame is about to load `url`, started by the page `from`, or by the browser itself
    /// (an address typed, an agent's `open`, back or reload) when none.
    pub fn navigation(&self, url: &str, from: Option<&str>) {
        self.ivars().initiators.borrow_mut().insert(url.to_owned(), from.map(str::to_owned));
    }

    fn log(&self, line: String) {
        if let Some(p) = self.ivars().pages.upgrade() {
            p.log(line);
        }
    }

    /// Ends every request this handler answers, for a web view going away: WebKit
    /// stops a task only when the page itself does, so a removed view's event stream would stay
    /// open to wheeld for as long as the app runs.
    pub fn close(&self) {
        self.ivars().closed.set(true);
        let keys: Vec<usize> = self.ivars().requests.borrow().keys().copied().collect();
        for key in keys {
            self.stop(key);
        }
        SCHEMES.with_borrow_mut(|m| m.remove(&self.ivars().id));
    }

    fn start(&self, task: &ProtocolObject<dyn WKURLSchemeTask>) {
        let pane = &self.ivars().pane;
        if self.ivars().closed.get() {
            unsafe { task.didFailWithError(&url_error(-999)) };
            return;
        }
        let request = unsafe { task.request() };
        let Some(page) = request.URL() else { return unsafe { task.didFailWithError(&url_error(-1000)) } };
        let address = page.absoluteString().map(|s| s.to_string()).unwrap_or_default();
        let method = request.HTTPMethod().map(|m| m.to_string()).unwrap_or_else(|| "GET".into());
        let document = request.mainDocumentURL().and_then(|d| d.absoluteString()).map(|d| d.to_string());
        let origin = request.valueForHTTPHeaderField(&NSString::from_str("Origin")).map(|o| o.to_string());
        let loopback = self.ivars().loopback;
        if loopback && !loopback::request_allowed(&address, document.as_deref(), origin.as_deref(), &method) {
            self.log(format!("browser pane {pane} request refused: {} asked by a page not on the loopback (origin {})", shown(&address), origin.as_deref().unwrap_or("none")));
            return unsafe { task.didFailWithError(&url_error(-1102)) };
        }
        // An artifact's page reaches its own folder, a loopback page the loopback; nothing else the token opens.
        let ws = &self.ivars().daemon.ws;
        let target = if loopback { loopback::daemon_url(&address, ws) } else { artifact_page::daemon_url(&address, ws, &self.ivars().folder) };
        let Some(target) = target.and_then(|t| artifact_page::target_of(&t)) else {
            self.log(format!("web pane {pane} request refused outside its folder: {}", shown(&address)));
            return unsafe { task.didFailWithError(&url_error(-1102)) };
        };
        let body = match (request.HTTPBody(), request.HTTPBodyStream()) {
            (Some(body), _) => body.to_vec(),
            (None, Some(stream)) => drain(&stream),
            (None, None) => vec![],
        };
        let mut accept = String::new();
        let mut headers = vec![];
        if let Some(fields) = request.allHTTPHeaderFields() {
            let (names, values) = fields.to_vecs();
            for (name, value) in names.into_iter().zip(values) {
                let lower = name.to_string().to_lowercase();
                if lower == "accept" {
                    accept = value.to_string();
                }
                if !DROPPED.contains(&lower.as_str()) {
                    headers.push((name.to_string(), value.to_string()));
                }
            }
        }
        let path = target.split('?').next().unwrap_or_default().to_owned();
        let streaming = path.ends_with("/.wheel/events") || accept.contains("text/event-stream") || accept.contains(LIVE_STREAM);
        let (cors, plan) = if loopback { self.loopback_plan(&request, &address, &path, document.as_deref(), origin.as_deref(), &method, &mut headers) } else { (None, Plan::default()) };
        let sent = PageRequest { method, target, headers, body };
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let document = document.as_deref() == Some(address.as_str());
        let key = key_of(task);
        let load = self.ivars().pages.upgrade().filter(|_| !streaming).and_then(|p| p.loading(pane));
        self.ivars()
            .requests
            .borrow_mut()
            .insert(key, Request { task: task.retain(), page, sent, serial, streaming, document, load, fetch: None, answer: None, cors, plan, scripts_ready: true, held_end: None, held: vec![] });
        if streaming {
            self.begin(key);
            return;
        }
        let now = GATE.with_borrow_mut(|g| {
            if g.free > 0 {
                g.free -= 1;
                true
            } else {
                g.waiting.push_back((ObjcWeak::from_retained(&self.retain()), key));
                false
            }
        });
        if now {
            self.begin(key);
        }
    }

    /// What a loopback request carries beyond the page's own: the host and origin the program sees
    /// as the browser on its machine sends them, and the cross-origin checks and cookies its hops need.
    #[allow(clippy::too_many_arguments)]
    fn loopback_plan(
        &self,
        request: &objc2_foundation::NSURLRequest,
        address: &str,
        path: &str,
        document: Option<&str>,
        origin: Option<&str>,
        method: &str,
        headers: &mut Vec<(String, String)>,
    ) -> (Option<(String, String)>, Plan) {
        if let Some(host) = url::Url::parse(address).ok().and_then(|u| u.host_str().map(str::to_lowercase)) {
            headers.push((loopback::HOST_HEADER.into(), host));
        }
        let cors = origin.and_then(|o| loopback::mac_origin(o).map(|mac| (o.to_owned(), mac)));
        if let Some((_, mac)) = &cors {
            headers.push((loopback::ORIGIN_HEADER.into(), mac.clone()));
        }
        let credentials = request.HTTPShouldHandleCookies();
        let mut asked = vec![];
        if let Some(fields) = request.allHTTPHeaderFields() {
            let (names, values) = fields.to_vecs();
            asked = names.into_iter().zip(values).map(|(n, v)| (n.to_string(), v.to_string())).collect();
        }
        let asked = loopback::page_headers(&asked, self.ivars().validators.borrow().get(address));
        let own = loopback::page_origin(address).and_then(|o| loopback::mac_origin(&o));
        let cross = cors.as_ref().filter(|(_, mac)| own.as_deref() != Some(mac.as_str())).map(|(_, mac)| Cross { origin: mac.clone(), credentials, headers: asked });
        // `SameSite`: a subresource weighs its site against the main document's; a top-level
        // navigation against the page that started it, or none when the browser did.
        let navigating = document == Some(address);
        let from = if navigating { self.ivars().initiators.borrow_mut().remove(address).unwrap_or_else(|| Some(address.to_owned())) } else { document.map(str::to_owned) };
        let context = if from.as_deref().and_then(loopback::site) == loopback::site(address) {
            Context::SameSite
        } else if navigating && method == "GET" {
            Context::CrossSiteNavigation
        } else {
            Context::CrossSite
        };
        let jar = (credentials && path.starts_with("/loopback/")).then_some(context);
        (cors, Plan { page: address.to_owned(), cross, jar })
    }

    /// Send request `key` to wheeld; false when it was stopped while it waited, so its place passes on.
    fn begin(&self, key: usize) -> bool {
        if self.ivars().closed.get() || !self.ivars().requests.borrow().contains_key(&key) {
            return false;
        }
        let mut requests = self.ivars().requests.borrow_mut();
        let Some(r) = requests.get_mut(&key) else { return false };
        let (stop, stopped) = wheel_proto::fetch::stop_pair();
        let (id, serial, daemon, sent, plan) = (self.ivars().id, r.serial, self.ivars().daemon.clone(), r.sent.clone(), r.plan.clone());
        self.log(format!("web pane {} page {} requested{}", self.ivars().pane, shown(&r.page.absoluteString().map(|s| s.to_string()).unwrap_or_default()), if daemon.pin.is_some() { " through the pinned connection" } else { "" }));
        let spawned = std::thread::Builder::new().name("wheel-page fetch".into()).spawn(move || {
            let ended = fetch(id, key, serial, &daemon, sent, plan, &stopped);
            post(id, key, serial, Event::Ended(ended.err()));
        });
        if let Err(e) = spawned {
            post(id, key, r.serial, Event::Ended(Some(Failure::Unreached(format!("no thread for the request: {e}")))));
        }
        r.fetch = Some(stop);
        true
    }

    /// WebKit stopped task `key` (or the view is closing): its fetch ends, and a gated one's place passes on.
    fn stop(&self, key: usize) {
        let Some(r) = self.ivars().requests.borrow_mut().remove(&key) else { return };
        // A request still waiting its turn leaves the line, so a later task at the same address is not started in its place.
        let me = self as *const Self;
        GATE.with_borrow_mut(|g| g.waiting.retain(|(h, k)| !(*k == key && h.load().is_some_and(|h| std::ptr::eq(&*h, me)))));
        if let Some(mut fetch) = r.fetch {
            fetch.stop();
            if !r.streaming {
                leave();
            }
        }
    }

    /// The answer WebKit gets: wheeld's status and headers under the page's own address, the body
    /// inflated and unframed, so its encoding and framing no longer apply.
    fn page_answer(r: &Request, length: Option<usize>) -> Option<Retained<NSHTTPURLResponse>> {
        let (status, headers) = r.answer.as_ref()?;
        let mut names = vec![];
        let mut values = vec![];
        for (name, value) in headers {
            if ["content-encoding", "transfer-encoding", "connection", "content-length"].contains(&name.to_lowercase().as_str()) {
                continue;
            }
            names.push(NSString::from_str(name));
            values.push(NSString::from_str(value));
        }
        if let Some(n) = length {
            names.push(NSString::from_str("Content-Length"));
            values.push(NSString::from_str(&n.to_string()));
        }
        let keys: Vec<&NSString> = names.iter().map(|n| &**n).collect();
        let headers = NSDictionary::from_retained_objects(&keys, &values);
        NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(NSHTTPURLResponse::alloc(), &r.page, *status as isize, Some(&NSString::from_str("HTTP/1.1")), Some(&headers))
    }

    fn answered(&self, key: usize, serial: u64, status: u16, headers: Vec<(String, String)>) {
        let mut requests = self.ivars().requests.borrow_mut();
        let Some(r) = requests.get_mut(&key).filter(|r| r.serial == serial) else { return };
        // 502 is wheeld saying nothing listens on the program's port, a connection refused to a page that reached it
        // directly: an EventSource tries again after that, and never after a status.
        if status == 502 && value(&r.sent.headers, "accept").is_some_and(|a| a.contains("text/event-stream")) {
            drop(requests);
            return self.completed(key, serial, Some(Failure::Unreached("its program is not listening".into())));
        }
        if self.ivars().loopback
            && let Some(kept) = loopback::Validators::of(&headers)
        {
            let mut validators = self.ivars().validators.borrow_mut();
            if validators.len() >= 512 {
                validators.clear();
            }
            validators.insert(r.plan.page.clone(), kept);
        }
        let headers = match &r.cors {
            Some((page, mac)) => loopback::page_answer(&headers, mac, page),
            None => headers,
        };
        // A loopback answer may have set cookies: the page's `document.cookie` reads the store again,
        // and a new document starts with a script made after them.
        if r.plan.jar.is_some()
            && let Some(pages) = self.ivars().pages.upgrade()
        {
            if r.document && !r.streaming {
                r.scripts_ready = false;
                let id = self.ivars().id;
                pages.scripts_for(&self.ivars().pane, &r.plan.page, move || {
                    if let Some(h) = SCHEMES.with_borrow(|m| m.get(&id).and_then(ObjcWeak::load)) {
                        h.scripts_made(key, serial);
                    }
                });
            } else {
                pages.cookies_changed(&self.ivars().pane);
            }
        }
        r.answer = Some((status, headers));
        if r.document
            && let Some(pages) = self.ivars().pages.upgrade()
        {
            pages.document_status(&self.ivars().pane, status as isize);
        }
        if r.streaming {
            match Self::page_answer(r, None) {
                Some(answer) => unsafe { r.task.didReceiveResponse(&answer) },
                None => {
                    let r = requests.remove(&key).unwrap();
                    drop(requests);
                    if let Some(mut f) = r.fetch {
                        f.stop();
                    }
                    unsafe { r.task.didFailWithError(&url_error(-1011)) };
                    return;
                }
            }
            self.log(format!("web pane {} page {} -> {status}, streaming", self.ivars().pane, shown(&r.page.absoluteString().map(|s| s.to_string()).unwrap_or_default())));
        }
    }

    fn received(&self, key: usize, serial: u64, data: &[u8]) {
        let mut requests = self.ivars().requests.borrow_mut();
        let Some(r) = requests.get_mut(&key).filter(|r| r.serial == serial) else { return };
        if r.streaming && !events(r.answer.as_ref()) {
            unsafe { r.task.didReceiveData(&NSData::with_bytes(data)) };
            return;
        }
        r.held.extend_from_slice(data);
        // An event stream is flushed at its last newline, so a page never sees half of a line.
        if r.streaming
            && let Some(last) = r.held.iter().rposition(|b| *b == b'\n')
        {
            let lines: Vec<u8> = r.held.drain(..=last).collect();
            unsafe { r.task.didReceiveData(&NSData::with_bytes(&lines)) };
        }
    }

    /// The page's scripts for request `key`'s document are made: its answer may go to WebKit.
    fn scripts_made(&self, key: usize, serial: u64) {
        let ended = {
            let mut requests = self.ivars().requests.borrow_mut();
            let Some(r) = requests.get_mut(&key).filter(|r| r.serial == serial) else { return };
            r.scripts_ready = true;
            r.held_end.take()
        };
        if let Some(failure) = ended {
            self.completed(key, serial, failure);
        }
    }

    fn completed(&self, key: usize, serial: u64, failure: Option<Failure>) {
        {
            let mut requests = self.ivars().requests.borrow_mut();
            let Some(r) = requests.get_mut(&key).filter(|r| r.serial == serial) else { return };
            if !r.scripts_ready {
                r.held_end = Some(failure);
                return;
            }
        }
        let Some(r) = self.ivars().requests.borrow_mut().remove(&key) else { return };
        if !r.streaming {
            leave();
        }
        let pane = &self.ivars().pane;
        let address = r.page.absoluteString().map(|s| s.to_string()).unwrap_or_default();
        if let Some(Failure::Refused(why)) = failure {
            let from = r.plan.cross.as_ref().map_or("-", |c| c.origin.as_str());
            self.log(format!("browser pane {pane} {} {} from {from} {why}", r.sent.method, shown(&address)));
            // NSURLErrorNoPermissionsToReadFile, as a refused request fails in the Swift app.
            unsafe { r.task.didFailWithError(&url_error(-1102)) };
            return;
        }
        if let Some(Failure::Unreached(error)) = failure {
            self.log(format!("web pane {pane} page {} failed: {error}", shown(&address)));
            if let (Some(load), Some(pages)) = (r.load, self.ivars().pages.upgrade()) {
                pages.lost_request(pane, load);
            }
            // NSURLErrorCannotConnectToHost: the page sees a network failure, as a browser shows one.
            unsafe { r.task.didFailWithError(&url_error(-1004)) };
            return;
        }
        unsafe {
            if r.streaming {
                if !r.held.is_empty() {
                    r.task.didReceiveData(&NSData::with_bytes(&r.held));
                }
            } else {
                let Some(answer) = Self::page_answer(&r, Some(r.held.len())) else { return r.task.didFailWithError(&url_error(-1011)) };
                self.log(format!("web pane {pane} page {} -> {}, {} bytes", shown(&address), answer.statusCode(), r.held.len()));
                r.task.didReceiveResponse(&answer);
                r.task.didReceiveData(&NSData::with_bytes(&r.held));
            }
            r.task.didFinish();
        }
    }
}
