//! The cookies of a page on wheeld's loopback (`wheel-loopback`, ADR-0005). WebKit gives a custom
//! scheme no cookies, so the page scheme sends them as a `Cookie` header and keeps the ones an answer
//! sets, in the web view's own cookie store as the page on that machine would hold them (http, its
//! host and path), and the page reads and writes them through a `document.cookie` a script gives it.
use block2::RcBlock;
use objc2::rc::Retained;
use objc2_foundation::{NSArray, NSDictionary, NSHTTPCookie, NSString, NSURL};
use objc2_web_kit::WKWebsiteDataStore;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ptr::NonNull,
};
use wheel_gpui_core::loopback::cookies::{self, Context};

/// The script message handler the page's `document.cookie` setter posts each line to.
pub const HANDLER: &str = "wheelCookie";
/// The page function `script` defines that replaces the page's cookies with the store's.
const SETTER: &str = "__wheelSetCookies";

type Job = Box<dyn FnOnce(Box<dyn FnOnce()>)>;

thread_local! {
    /// Cookie work in order: a request the page sends right after `document.cookie = …` carries the cookie.
    static QUEUE: RefCell<(bool, VecDeque<Job>)> = RefCell::default();
}

/// Run `job` after every one queued before it; it calls the function it is handed when it is done.
fn queue(job: impl FnOnce(Box<dyn FnOnce()>) + 'static) {
    QUEUE.with_borrow_mut(|(_, q)| q.push_back(Box::new(job)));
    next();
}

fn next() {
    let job = QUEUE.with_borrow_mut(|(running, q)| {
        if *running {
            return None;
        }
        let job = q.pop_front()?;
        *running = true;
        Some(job)
    });
    if let Some(job) = job {
        job(Box::new(|| {
            QUEUE.with_borrow_mut(|(running, _)| *running = false);
            next();
        }));
    }
}

/// A once-only callback a block that WebKit types as `Fn` can hold.
fn once<A>(f: impl FnOnce(A) + 'static) -> impl Fn(A) + 'static {
    let f = Cell::new(Some(f));
    move |a| {
        if let Some(f) = f.take() {
            f(a);
        }
    }
}

fn all(store: &WKWebsiteDataStore, done: impl FnOnce(Vec<Retained<NSHTTPCookie>>) + 'static) {
    let done = once(done);
    let block = RcBlock::new(move |cookies: NonNull<NSArray<NSHTTPCookie>>| done(unsafe { cookies.as_ref() }.to_vec()));
    unsafe { store.httpCookieStore().getAllCookies(&block) };
}

/// The host and path a cookie is matched against for the page at `url` (an http URL).
fn host_path(url: &str) -> Option<(String, String)> {
    let url = url::Url::parse(url).ok()?;
    let host = url.host_str()?.to_lowercase();
    let path = if url.path().is_empty() { "/".to_owned() } else { url.path().to_owned() };
    Some((host, path))
}

fn live(cookie: &NSHTTPCookie) -> bool {
    cookie.expiresDate().is_none_or(|d| d.timeIntervalSinceNow() > 0.)
}

fn matches(cookie: &NSHTTPCookie, host: &str, path: &str) -> bool {
    cookies::carries(&cookie.domain().to_string(), host) && cookies::path_matches(&cookie.path().to_string(), path) && live(cookie)
}

/// The `Cookie` header a request to `url` (the page on wheeld's machine) in `context` carries from
/// `store`, after the page's own writes before it; none when no cookie goes there. A cookie goes
/// only where its `SameSite` lets it.
pub fn header(store: Retained<WKWebsiteDataStore>, url: &str, context: Context, done: impl FnOnce(Option<String>) + 'static) {
    let Some((host, path)) = host_path(url) else { return done(None) };
    queue(move |finished| {
        all(&store, move |held| {
            let sent: Vec<String> = held
                .iter()
                .filter(|c| matches(c, &host, &path) && cookies::same_site_allows(c.sameSitePolicy().map(|p| p.to_string()).as_deref(), context))
                .map(|c| format!("{}={}", c.name(), c.value()))
                .collect();
            finished();
            done((!sent.is_empty()).then(|| sent.join("; ")));
        });
    });
}

/// The cookies a page's script sees at `url`: those a request there carries, HttpOnly ones left out.
pub fn script_cookies(store: &WKWebsiteDataStore, url: &str, done: impl FnOnce(Vec<(String, String)>) + 'static) {
    let Some((host, path)) = host_path(url) else { return done(vec![]) };
    all(store, move |held| done(held.iter().filter(|c| !c.isHTTPOnly() && matches(c, &host, &path)).map(|c| (c.name().to_string(), c.value().to_string())).collect()));
}

/// The cookies the `Set-Cookie` `line` makes for `url`, as WebKit reads an http answer's.
fn parsed(line: &str, url: &str) -> Vec<Retained<NSHTTPCookie>> {
    let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else { return vec![] };
    let fields = NSDictionary::from_retained_objects(&[&*NSString::from_str("Set-Cookie")], &[NSString::from_str(line)]);
    NSHTTPCookie::cookiesWithResponseHeaderFields_forURL(&fields, &url).to_vec()
}

/// Store `cookies` one after another, then run `done`.
fn set_all(store: Retained<WKWebsiteDataStore>, mut cookies: Vec<Retained<NSHTTPCookie>>, done: Box<dyn FnOnce()>) {
    let Some(cookie) = cookies.pop() else { return done() };
    let rest = store.clone();
    let next = once(move |()| set_all(rest, cookies, done));
    let block = RcBlock::new(move || next(()));
    unsafe { store.httpCookieStore().setCookie_completionHandler(&cookie, Some(&block)) };
}

/// Keep the cookies an answer for `url` set (each `Set-Cookie` line), as WebKit does for an http answer.
pub fn keep(store: Retained<WKWebsiteDataStore>, url: &str, lines: Vec<String>, done: impl FnOnce() + 'static) {
    let made: Vec<Retained<NSHTTPCookie>> = lines.iter().flat_map(|l| parsed(l, url)).collect();
    let done: Box<dyn FnOnce()> = Box::new(done);
    queue(move |finished| {
        set_all(
            store,
            made,
            Box::new(move || {
                finished();
                done();
            }),
        )
    });
}

/// Keep a cookie the page's script set (`document.cookie = line`) at `url`, as a browser does:
/// never HttpOnly, and never over an HttpOnly cookie of the same name. An expired one deletes its namesake.
pub fn keep_script(store: Retained<WKWebsiteDataStore>, url: &str, line: &str, done: impl FnOnce() + 'static) {
    let Some((host, _)) = host_path(url) else { return done() };
    let mut parts = line.split(';');
    let first = parts.next().unwrap_or_default().to_owned();
    let cleaned: Vec<String> = std::iter::once(first).chain(parts.filter(|a| !a.trim().eq_ignore_ascii_case("httponly")).map(str::to_owned)).collect();
    let made: Vec<Retained<NSHTTPCookie>> = parsed(&cleaned.join(";"), url).into_iter().filter(|c| cookies::carries(&c.domain().to_string(), &host)).collect();
    let done: Box<dyn FnOnce()> = Box::new(done);
    queue(move |finished| {
        all(&store.clone(), move |held| {
            let guarded = |c: &NSHTTPCookie| held.iter().any(|h| h.isHTTPOnly() && h.name() == c.name() && cookies::carries(&h.domain().to_string(), &host));
            let (gone, set): (Vec<_>, Vec<_>) = made.into_iter().filter(|c| !guarded(c)).partition(|c| !live(c));
            let old: Vec<Retained<NSHTTPCookie>> =
                held.iter().filter(|h| gone.iter().any(|c| h.name() == c.name() && h.domain() == c.domain() && h.path() == c.path())).cloned().collect();
            let cookie_store = unsafe { store.httpCookieStore() };
            for cookie in &old {
                unsafe { cookie_store.deleteCookie_completionHandler(cookie, None) };
            }
            set_all(
                store,
                set,
                Box::new(move || {
                    finished();
                    done();
                }),
            );
        })
    });
}

fn pairs_json(cookies: &[(String, String)]) -> String {
    serde_json::to_string(&cookies.iter().map(|(k, v)| [k, v]).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into())
}

/// Script that replaces the page's `document.cookie` with `cookies`, after the store changed.
pub fn refresh_script(cookies: &[(String, String)]) -> String {
    format!("window.{SETTER} && window.{SETTER}({}); 0", pairs_json(cookies))
}

/// Script, added before the page loads, that gives a page under the custom scheme the
/// `document.cookie` WebKit gives it none of: reading returns `cookies` and what the page set since;
/// writing updates that and posts the line to [`HANDLER`], which keeps it with [`keep_script`].
pub fn script(cookies: &[(String, String)]) -> String {
    let initial = pairs_json(cookies);
    format!(
        r#"(() => {{
  const jar = new Map({initial});
  Object.defineProperty(window, '{SETTER}', {{
    value: (pairs) => {{ jar.clear(); for (const [k, v] of pairs) jar.set(k, v); }},
  }});
  Object.defineProperty(Document.prototype, 'cookie', {{
    configurable: true,
    get() {{ return [...jar].map(([k, v]) => k + '=' + v).join('; '); }},
    set(line) {{
      const text = String(line);
      const parts = text.split(';');
      const first = parts[0], eq = first.indexOf('=');
      const name = (eq < 0 ? '' : first.slice(0, eq)).trim();
      const value = (eq < 0 ? first : first.slice(eq + 1)).trim();
      const attrs = parts.slice(1).map((a) => a.trim().toLowerCase());
      const gone = attrs.some((a) => /^max-age=(0|-)/.test(a)
        || (a.startsWith('expires=') && Date.parse(a.slice(8)) <= Date.now()));
      if (gone) jar.delete(name); else jar.set(name, value);
      try {{ window.webkit.messageHandlers.{HANDLER}.postMessage(text); }} catch (e) {{}}
    }},
  }});
}})();"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cookie_script_starts_from_the_stores_cookies_and_posts_each_write() {
        let s = script(&[("a".into(), "1".into()), ("b\"".into(), "x".into())]);
        assert!(s.contains(r#"new Map([["a","1"],["b\"","x"]])"#), "{s}");
        assert!(s.contains("window.webkit.messageHandlers.wheelCookie.postMessage(text)"));
        assert_eq!(refresh_script(&[]), "window.__wheelSetCookies && window.__wheelSetCookies([]); 0");
    }
}
