//! The `wheel-page` scheme an artifact's page is opened under (ADR-0048): each request the page
//! makes is fetched from wheeld with the token in a header, for the pane's own folder only, and
//! handed to WebKit as the scheme task's answer. The page's origin is the scheme and a fixed host,
//! so its storage stays with it when wheeld comes back on another port. A request goes over the
//! same connection the app's socket makes (`Daemon::send`): plain on this machine, TLS trusting
//! only the pinned certificate to another, which URLSession's App Transport Security would refuse.
use crate::main_thread;
use dispatch2::DispatchQueue;
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadOnly, Message as _, define_class, msg_send,
    rc::{Retained, Weak as ObjcWeak},
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_foundation::{NSData, NSDictionary, NSError, NSHTTPURLResponse, NSInputStream, NSString, NSURL};
use crate::platform::WKWebView;
use objc2_web_kit::{WKURLSchemeHandler, WKURLSchemeTask};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::Weak,
};
use wheel_gpui_core::{artifact_page, native::Daemon};
use wheel_proto::fetch::{PageRequest, Stop, Streamed};

use crate::pages::Pages;

/// Page requests in flight across every pane. wheeld's remote listener refuses a client its 16th
/// open connection, and a page opens one per file; the event streams never count, since they stay open.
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

/// One request the page made.
struct Request {
    task: Task,
    /// The page address WebKit asked for, the answer's URL.
    page: Retained<NSURL>,
    /// What goes to wheeld once the request has its turn.
    sent: PageRequest,
    serial: u64,
    /// The page's event stream (or any `text/event-stream`), handed over as it arrives and never gated.
    streaming: bool,
    /// The main frame's document, whose status the pane reports.
    document: bool,
    /// Ends the fetch, once started; a gated one holds a place until it ends.
    fetch: Option<Stop>,
    /// wheeld's status and headers, once they came.
    answer: Option<(u16, Vec<(String, String)>)>,
    /// A whole body held until it ends, or a stream's bytes after its last newline.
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
        fn start_task(&self, _web: &WKWebView, task: &ProtocolObject<dyn WKURLSchemeTask>) {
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
    Ended(Option<String>),
}

fn post(id: usize, key: usize, serial: u64, event: Event) {
    DispatchQueue::main().exec_async(move || {
        let Some(h) = SCHEMES.with_borrow(|m| m.get(&id).and_then(ObjcWeak::load)) else { return };
        match event {
            Event::Streamed(Streamed::Head { status, headers }) => h.answered(key, serial, status, headers),
            Event::Streamed(Streamed::Chunk(data)) => h.received(key, serial, &data),
            Event::Ended(error) => h.completed(key, serial, error),
        }
    });
}

fn key_of(task: &ProtocolObject<dyn WKURLSchemeTask>) -> usize {
    std::ptr::from_ref(task) as *const () as usize
}

/// Headers the page's own request carries that wheeld must not see: any `Origin` makes it refuse
/// the request as a browser's, the token goes in its own header, and the body must come
/// uncompressed, since nothing here inflates it.
const DROPPED: [&str; 7] = ["origin", "referer", "host", "cookie", "authorization", "accept-encoding", "content-length"];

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
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let this = main_thread().alloc::<Self>().set_ivars(SchemeIvars {
            id,
            pane: pane.to_owned(),
            folder: folder.to_owned(),
            daemon,
            pages,
            requests: RefCell::default(),
            closed: Cell::new(false),
        });
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        SCHEMES.with_borrow_mut(|m| m.insert(id, ObjcWeak::from_retained(&this)));
        this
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
        // An artifact's page reaches its own folder; nothing else the token opens.
        let Some(target) = artifact_page::daemon_url(&address, &self.ivars().daemon.ws, &self.ivars().folder).and_then(|t| artifact_page::target_of(&t)) else {
            self.log(format!("web pane {pane} request refused outside its folder: {}", shown(&address)));
            return unsafe { task.didFailWithError(&url_error(-1102)) };
        };
        let method = request.HTTPMethod().map(|m| m.to_string()).unwrap_or_else(|| "GET".into());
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
        let path = target.split('?').next().unwrap_or_default();
        let streaming = path.ends_with("/.wheel/events") || accept.contains("text/event-stream");
        let sent = PageRequest { method, target, headers, body };
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let document = request.mainDocumentURL().is_some_and(|d| d.isEqual(Some(&page)));
        let key = key_of(task);
        self.ivars()
            .requests
            .borrow_mut()
            .insert(key, Request { task: task.retain(), page, sent, serial, streaming, document, fetch: None, answer: None, held: vec![] });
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

    /// Send request `key` to wheeld; false when it was stopped while it waited, so its place passes on.
    fn begin(&self, key: usize) -> bool {
        if self.ivars().closed.get() || !self.ivars().requests.borrow().contains_key(&key) {
            return false;
        }
        let mut requests = self.ivars().requests.borrow_mut();
        let Some(r) = requests.get_mut(&key) else { return false };
        let (stop, stopped) = wheel_proto::fetch::stop_pair();
        let (id, serial, daemon, sent) = (self.ivars().id, r.serial, self.ivars().daemon.clone(), r.sent.clone());
        self.log(format!("web pane {} page {} requested{}", self.ivars().pane, shown(&r.page.absoluteString().map(|s| s.to_string()).unwrap_or_default()), if daemon.pin.is_some() { " through the pinned connection" } else { "" }));
        let spawned = std::thread::Builder::new().name("wheel-page fetch".into()).spawn(move || {
            let ended = daemon.send(sent, stopped, |s| post(id, key, serial, Event::Streamed(s)));
            post(id, key, serial, Event::Ended(ended.err()));
        });
        if let Err(e) = spawned {
            post(id, key, r.serial, Event::Ended(Some(format!("no thread for the request: {e}"))));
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
        r.held.extend_from_slice(data);
        // A stream is flushed at its last newline, so a page never sees half of a line.
        if r.streaming
            && let Some(last) = r.held.iter().rposition(|b| *b == b'\n')
        {
            let lines: Vec<u8> = r.held.drain(..=last).collect();
            unsafe { r.task.didReceiveData(&NSData::with_bytes(&lines)) };
        }
    }

    fn completed(&self, key: usize, serial: u64, error: Option<String>) {
        if !self.ivars().requests.borrow().get(&key).is_some_and(|r| r.serial == serial) {
            return;
        }
        let Some(r) = self.ivars().requests.borrow_mut().remove(&key) else { return };
        if !r.streaming {
            leave();
        }
        let pane = &self.ivars().pane;
        let address = r.page.absoluteString().map(|s| s.to_string()).unwrap_or_default();
        if let Some(error) = error {
            self.log(format!("web pane {pane} page {} failed: {error}", shown(&address)));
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
