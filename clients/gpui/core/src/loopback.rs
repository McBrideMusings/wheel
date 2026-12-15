//! How a client that draws a browser pane's page itself reaches the Mac's loopback (ADR-0005): the
//! `wheel-loopback` scheme a page loads under, the cross-origin rules (CORS) the scheme handler
//! applies that WebKit does not, and the cookie matching it does for a custom scheme. The rules are
//! WheelKit's `BrowserPanes`, `LoopbackCORS` and `CookieMatch`, so the phone and this client agree.
//!
//! WebKit hands a cross-origin request under `wheel-loopback` to the scheme handler with an `Origin`
//! naming the page (`wheel-loopback://localhost:5173`), with cookies wanted only when the page asked
//! for credentials, and checks the answer's `Access-Control-Allow-Origin` and, for credentials, its
//! `Access-Control-Allow-Credentials`. It sends no preflight and checks no `Allow-Methods` or
//! `Allow-Headers`: the handler does those with the page's origin as the Mac names it
//! (`http://localhost:5173`), and turns that origin in an answer back into the page's own.
use url::{Position, Url};

/// The scheme a page of the Mac's loopback loads under, so it keeps one origin and its
/// root-relative links resolve on it; each request is fetched from the daemon's `/loopback/<port>/`.
pub const SCHEME: &str = "wheel-loopback";
/// The header wheeld's `/loopback/<port>/` takes the page's Mac origin in; the program at the port
/// sees it as the request's `Origin`.
pub const ORIGIN_HEADER: &str = "Wheel-Page-Origin";
/// The header wheeld's `/loopback/<port>/` takes the loopback host the page named in; the program
/// sees it with the port as the request's `Host`.
pub const HOST_HEADER: &str = "Wheel-Page-Host";

const LOOPBACK_HOSTS: [&str; 5] = ["localhost", "127.0.0.1", "[::1]", "::1", "0.0.0.0"];

/// The methods a cross-origin request may use with no preflight.
const SAFELISTED_METHODS: [&str; 3] = ["GET", "HEAD", "POST"];

/// Headers WebKit writes on every request itself; a page never sets them.
const ENGINE_HEADERS: [&str; 4] = ["origin", "referer", "user-agent", "accept-encoding"];

type Headers = [(String, String)];

/// The loopback host of `u` (lowercased), or None when it is not one of the Mac's.
fn loopback_host(u: &Url) -> Option<String> {
    let host = u.host_str()?.to_lowercase();
    LOOPBACK_HOSTS.contains(&host.as_str()).then_some(host)
}

/// `url` parsed, when it is under `SCHEME`.
fn loopback_url(url: &str) -> Option<Url> {
    Url::parse(url).ok().filter(|u| u.scheme() == SCHEME)
}

/// Where a phone loads `page`: a page of the Mac's loopback (`http://localhost:5173/x`) under
/// `SCHEME` with the same host, port, path and query; None for any other page, which loads as it is.
pub fn phone_page(page: &str) -> Option<String> {
    let u = Url::parse(page).ok().filter(|u| u.scheme() == "http")?;
    let host = loopback_host(&u)?;
    let port = u.port().unwrap_or(80);
    Some(format!("{SCHEME}://{host}:{port}{}", &u[Position::BeforePath..]))
}

/// The page a phone's `SCHEME` address stands for, as the Mac would open it; any other address as
/// it is.
pub fn mac_page(url: &str) -> String {
    let Some(u) = loopback_url(url) else { return url.to_string() };
    let Some(host) = u.host_str() else { return url.to_string() };
    let port = u.port().filter(|p| *p != 80).map(|p| format!(":{p}")).unwrap_or_default();
    format!("http://{host}{port}{}", &u[Position::BeforePath..])
}

/// Whether a `method` request for `url` comes from a page the loopback handler may serve: its main
/// `document` is under `SCHEME`, and the `origin` it was sent with, if any, is a loopback page's
/// too. With no `Origin`, a request to another origin than the document's (an image, a script, a
/// frame) may only `GET` or `HEAD`, since it may come from another site framed in the page; a page
/// from anywhere else never reaches the Mac's loopback. Which ports are reached is wheeld's to
/// decide, and a request to another port than the page's is held to CORS.
pub fn request_allowed(url: &str, document: Option<&str>, origin: Option<&str>, method: &str) -> bool {
    let Some(document) = document else { return false };
    if loopback_url(document).is_none() || loopback_url(url).is_none() {
        return false;
    }
    match origin {
        None => matches!(method, "GET" | "HEAD") || same_origin(document, url),
        Some(origin) => mac_origin(origin).is_some(),
    }
}

/// The daemon's address for a request under `SCHEME`: `/loopback/<port><path>` with the same query
/// on the daemon's HTTP side (`ws` becomes `http`, `wss` becomes `https`). `daemon`'s own query (its
/// token) is not carried over. None for any other address, a host that is not the Mac's loopback
/// included.
pub fn daemon_url(page: &str, daemon: &str) -> Option<String> {
    let page = loopback_url(page)?;
    let port = page.port()?;
    loopback_host(&page)?;
    let mut out = Url::parse(daemon).ok()?;
    let scheme = if out.scheme() == "wss" { "https" } else { "http" };
    out.set_scheme(scheme).ok()?;
    let path = if page.path().is_empty() { "/" } else { page.path() };
    out.set_path(&format!("/loopback/{port}{path}"));
    out.set_query(page.query());
    out.set_fragment(None);
    Some(out.to_string())
}

/// The Mac's page a wheeld `/loopback/<port>/<path>?<query>` URL stands for, on the host `page` (a
/// `SCHEME` page) names; None for a URL that is not a loopback one.
pub fn mac_page_of(page: &str, url: &str) -> Option<String> {
    let host = Url::parse(page)
        .ok()
        .and_then(|p| p.host_str().map(str::to_lowercase))
        .unwrap_or_else(|| "localhost".to_string());
    let u = Url::parse(url).ok()?;
    let parts: Vec<&str> = u.path().splitn(3, '/').collect();
    if parts.len() < 3 || parts[1] != "loopback" {
        return None;
    }
    let port: u16 = parts[2].split('/').next()?.parse().ok()?;
    let rest = parts[2].find('/').map(|i| &parts[2][i..]).unwrap_or("/");
    let tail = &u[Position::AfterPath..];
    Some(format!("http://{host}:{port}{rest}{tail}"))
}

/// The origin of a `SCHEME` address as WebKit writes it in `Origin` (`wheel-loopback://localhost:5173`);
/// None for any other address.
pub fn page_origin(url: &str) -> Option<String> {
    let u = loopback_url(url)?;
    let host = loopback_host(&u)?;
    let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
    Some(format!("{SCHEME}://{host}{port}"))
}

/// The origin the Mac's browser has for a page whose origin on the phone is `origin`:
/// `wheel-loopback://localhost:5173` is `http://localhost:5173`, and port 80 goes unwritten. None
/// for an origin that is not on the loopback scheme (a public site's, or `null`).
pub fn mac_origin(origin: &str) -> Option<String> {
    let page = page_origin(origin).filter(|p| *p == origin.to_lowercase())?;
    let u = Url::parse(&page).ok()?;
    let port = u.port().filter(|p| *p != 80).map(|p| format!(":{p}")).unwrap_or_default();
    Some(format!("http://{}{port}", u.host_str()?))
}

/// Whether `a` and `b`, two `SCHEME` addresses, have one origin, with port 80 the same written or
/// not.
pub fn same_origin(a: &str, b: &str) -> bool {
    match page_origin(a).and_then(|o| mac_origin(&o)) {
        Some(a) => Some(a) == page_origin(b).and_then(|o| mac_origin(&o)),
        None => false,
    }
}

/// The site of a `SCHEME` address for `SameSite`: the Mac's host, so every port of `localhost` is
/// one site and `127.0.0.1` is another.
pub fn site(url: &str) -> Option<String> {
    let origin = page_origin(url).and_then(|o| mac_origin(&o))?;
    Url::parse(&origin).ok()?.host_str().map(str::to_string)
}

/// What an earlier answer for a page said about its version, which WebKit sends back by itself when
/// it revalidates the page (a reload).
#[derive(Clone, Debug, PartialEq)]
pub struct Validators {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

impl Validators {
    /// The validators of `answer`; None when it has none.
    pub fn of(answer: &Headers) -> Option<Self> {
        let v = Validators { etag: value(answer, "ETag"), last_modified: value(answer, "Last-Modified") };
        (v.etag.is_some() || v.last_modified.is_some()).then_some(v)
    }
}

/// `headers` without those WebKit added itself to revalidate the page `revalidating` came from: an
/// `If-None-Match` or `If-Modified-Since` that repeats them, and the `Cache-Control: max-age=0`
/// beside it. The page's request is weighed for a preflight by what is left.
pub fn page_headers(headers: &Headers, revalidating: Option<&Validators>) -> Vec<(String, String)> {
    let Some(validators) = revalidating else { return headers.to_vec() };
    let repeats = |(name, v): &(String, String)| {
        let (n, v) = (name.to_lowercase(), Some(v.trim()));
        (n == "if-none-match" && v == validators.etag.as_deref())
            || (n == "if-modified-since" && v == validators.last_modified.as_deref())
    };
    let revalidates = headers.iter().any(repeats);
    headers
        .iter()
        .filter(|h| {
            !repeats(h)
                && !(revalidates && h.0.eq_ignore_ascii_case("cache-control") && h.1.trim() == "max-age=0")
        })
        .cloned()
        .collect()
}

/// The headers a request keeps when a redirect turns it into a `GET` with no body.
pub fn without_body(headers: &Headers) -> Vec<(String, String)> {
    const BODY: [&str; 4] = ["content-type", "content-encoding", "content-language", "content-location"];
    headers.iter().filter(|(n, _)| !BODY.contains(&n.to_lowercase().as_str())).cloned().collect()
}

/// The names a preflight must ask for: each header of `headers` that is not CORS-safelisted,
/// lowercased and sorted, as `Access-Control-Request-Headers` lists them.
pub fn unsafe_header_names(headers: &Headers) -> Vec<String> {
    let page: Vec<&(String, String)> =
        headers.iter().filter(|(n, _)| !ENGINE_HEADERS.contains(&n.to_lowercase().as_str())).collect();
    let safe = |h: &(String, String)| safelisted(&h.0.to_lowercase(), &h.1);
    // Safelisted values add up to at most 1024 bytes; past that every one counts as unsafe.
    let total: usize = page.iter().filter(|h| safe(h)).map(|h| h.1.len()).sum();
    let mut names: Vec<String> =
        page.iter().filter(|h| total > 1024 || !safe(h)).map(|h| h.0.to_lowercase()).collect();
    names.sort();
    names.dedup();
    names
}

/// Whether a cross-origin request with `method` and `headers` is sent only after a preflight.
pub fn needs_preflight(method: &str, headers: &Headers) -> bool {
    !SAFELISTED_METHODS.contains(&method) || !unsafe_header_names(headers).is_empty()
}

/// The headers of the preflight `OPTIONS` for `method` and `headers`.
pub fn preflight_headers(method: &str, headers: &Headers) -> Vec<(String, String)> {
    let mut out = vec![("Access-Control-Request-Method".to_string(), method.to_string())];
    let names = unsafe_header_names(headers);
    if !names.is_empty() {
        out.push(("Access-Control-Request-Headers".to_string(), names.join(",")));
    }
    out
}

/// Why the preflight's answer (`status`, `answer`) refuses a request from the Mac origin `origin`
/// with `method` and `headers`, `credentials` when the page asked for them; None when it allows it.
pub fn preflight_refusal(
    status: u16,
    answer: &Headers,
    origin: &str,
    method: &str,
    headers: &Headers,
    credentials: bool,
) -> Option<String> {
    if !(200..300).contains(&status) {
        return Some(format!("the preflight answered {status}"));
    }
    if let Some(why) = origin_refusal(answer, origin, credentials) {
        return Some(why);
    }
    let methods = list(answer, "Access-Control-Allow-Methods");
    let listed = |m: &str| methods.iter().any(|x| x == m);
    if !SAFELISTED_METHODS.contains(&method) && !listed(method) && (credentials || !listed("*")) {
        return Some(format!("Access-Control-Allow-Methods does not allow {method}"));
    }
    let allowed: Vec<String> = list(answer, "Access-Control-Allow-Headers").iter().map(|h| h.to_lowercase()).collect();
    let wildcard = allowed.iter().any(|a| a == "*");
    for name in unsafe_header_names(headers) {
        if allowed.contains(&name) {
            continue;
        }
        // A wildcard never covers Authorization, nor any header of a request with credentials.
        if credentials || name == "authorization" || !wildcard {
            return Some(format!("Access-Control-Allow-Headers does not allow {name}"));
        }
    }
    None
}

/// Why an answer's `Access-Control-Allow-Origin` and `-Credentials` refuse the Mac origin `origin`:
/// the check every answer to a cross-origin request passes, a redirect's included.
pub fn origin_refusal(answer: &Headers, origin: &str, credentials: bool) -> Option<String> {
    let allow = value(answer, "Access-Control-Allow-Origin");
    let refused = || {
        format!("Access-Control-Allow-Origin is {}, not {origin}", allow.as_deref().unwrap_or("missing"))
    };
    if credentials {
        if allow.as_deref() != Some(origin) {
            return Some(refused());
        }
        if value(answer, "Access-Control-Allow-Credentials").as_deref() != Some("true") {
            return Some("Access-Control-Allow-Credentials is not true".to_string());
        }
    } else if allow.as_deref() != Some("*") && allow.as_deref() != Some(origin) {
        return Some(refused());
    }
    None
}

/// `answer` as WebKit checks it for the page at `page_origin`: an `Access-Control-Allow-Origin`
/// naming the page's Mac origin `origin` names the page's own.
pub fn page_answer(answer: &Headers, origin: &str, page_origin: &str) -> Vec<(String, String)> {
    answer
        .iter()
        .map(|(n, v)| {
            let swap = n.eq_ignore_ascii_case("access-control-allow-origin") && v.trim() == origin;
            (n.clone(), if swap { page_origin.to_string() } else { v.clone() })
        })
        .collect()
}

/// The trimmed value of the first header called `name`, whatever its case.
fn value(headers: &Headers, name: &str) -> Option<String> {
    headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string())
}

/// The comma-separated entries of header `name`.
fn list(headers: &Headers, name: &str) -> Vec<String> {
    value(headers, name)
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Whether the header `name` (lowercased) with `value` is CORS-safelisted.
fn safelisted(name: &str, value: &str) -> bool {
    let unsafe_byte = |b: &u8| (*b < 0x20 && *b != 0x09) || *b == 0x7F || b"\"():<>?@[\\]{}".contains(b);
    if value.len() > 128 {
        return false;
    }
    match name {
        "accept" => !value.bytes().any(|b| unsafe_byte(&b)),
        "accept-language" | "content-language" => {
            value.bytes().all(|b| b.is_ascii_alphanumeric() || b" *,-.;=".contains(&b))
        }
        "content-type" => {
            if value.bytes().any(|b| unsafe_byte(&b)) {
                return false;
            }
            let essence = value.split(';').find(|s| !s.is_empty()).unwrap_or("").trim().to_lowercase();
            ["application/x-www-form-urlencoded", "multipart/form-data", "text/plain"].contains(&essence.as_str())
        }
        // Only `bytes=<start>-` or `bytes=<start>-<end>`.
        "range" => {
            let Some(spec) = value.strip_prefix("bytes=") else { return false };
            let Some((first, last)) = spec.split_once('-') else { return false };
            let Ok(start) = first.parse::<u64>() else { return false };
            last.is_empty() || last.parse::<u64>().is_ok_and(|end| end >= start)
        }
        _ => false,
    }
}

/// How a browser matches a stored cookie to a request, for a client that sends the `Cookie` header
/// itself because WebKit adds none to a custom scheme's requests.
pub mod cookies {
    /// The request a cookie is weighed for under its `SameSite` attribute.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Context {
        /// The request's site is the site of the page that sends it.
        SameSite,
        /// Another site's top-level `GET` navigation to it.
        CrossSiteNavigation,
        /// Any other request from another site.
        CrossSite,
    }

    /// Whether a cookie set for `domain` goes with a request to `host`, as a browser matches it: the
    /// same host, or `host` inside the cookie's domain (`.example.com` reaches `www.example.com`).
    pub fn carries(domain: &str, host: &str) -> bool {
        let (domain, host) = (domain.to_lowercase(), host.to_lowercase());
        // A cookie set with a Domain attribute is stored with a leading dot and goes to the
        // domain's subdomains too; one without it goes to its own host only.
        if !domain.starts_with('.') {
            return !domain.is_empty() && host == domain;
        }
        let bare = domain.trim_start_matches('.');
        !bare.is_empty() && (host == bare || host.ends_with(&format!(".{bare}")))
    }

    /// Whether a cookie whose `SameSite` is `policy` (`strict`, `lax`, or None or `none` for none)
    /// goes with a request in `context`. A cookie that names no `SameSite` is sent as `None`, as
    /// WebKit (the Mac's browser) sends it.
    pub fn same_site_allows(policy: Option<&str>, context: Context) -> bool {
        match policy.map(str::to_lowercase).as_deref() {
            Some("strict") => context == Context::SameSite,
            Some("lax") => context != Context::CrossSite,
            _ => true,
        }
    }

    /// Whether a cookie of `path` goes with a request for `request_path`: the same path, or one
    /// under it on a `/` boundary (`/app` goes to `/app/x`, never to `/application`).
    pub fn path_matches(path: &str, request_path: &str) -> bool {
        let request = if request_path.is_empty() { "/" } else { request_path };
        request.starts_with(path)
            && (request.len() == path.len() || path.ends_with('/') || request[path.len()..].starts_with('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::cookies::{self, Context};
    use super::*;

    fn h(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect()
    }

    /// `base` with `extra` set over it, as a dictionary merge.
    fn merged(base: &[(&str, &str)], extra: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut out = h(base);
        for (n, v) in h(extra) {
            match out.iter_mut().find(|(k, _)| *k == n) {
                Some(slot) => slot.1 = v,
                None => out.push((n, v)),
            }
        }
        out
    }

    const A: &str = "wheel-loopback://localhost:5173/app";
    const B: &str = "wheel-loopback://localhost:3000/api";

    #[test]
    fn the_url_crate_reads_the_loopback_scheme_as_the_code_assumes() {
        let u = Url::parse("wheel-loopback://LOCALHOST:80").unwrap();
        assert_eq!((u.host_str(), u.port(), u.path()), (Some("LOCALHOST"), Some(80), ""));
        let v6 = Url::parse("wheel-loopback://[::1]:3000/x").unwrap();
        assert_eq!((v6.host_str(), v6.port()), (Some("[::1]"), Some(3000)));
        let bare = Url::parse("wheel-loopback://localhost/").unwrap();
        assert_eq!(bare.port(), None);
    }

    #[test]
    fn loopback_pages_round_trip_through_their_scheme() {
        let phone = phone_page("http://localhost:5173/app?x=1#top");
        assert_eq!(phone.as_deref(), Some("wheel-loopback://localhost:5173/app?x=1#top"));
        assert_eq!(mac_page(&phone.unwrap()), "http://localhost:5173/app?x=1#top");
        assert_eq!(phone_page("http://127.0.0.1:8080").as_deref(), Some("wheel-loopback://127.0.0.1:8080/"));
        assert_eq!(phone_page("http://LOCALHOST/").as_deref(), Some("wheel-loopback://localhost:80/"));
        assert_eq!(mac_page(&phone_page("http://localhost/").unwrap()), "http://localhost/");
        assert_eq!(phone_page("https://localhost:5173/"), None);
        assert_eq!(phone_page("https://example.com/"), None);
        assert_eq!(phone_page("http://localhost.example.com:5173/"), None);
        assert_eq!(mac_page("https://example.com/a"), "https://example.com/a");

        let daemon = "wss://mac.local:7421/ws?token=t";
        let request = "wheel-loopback://localhost:5173/assets/app.js?v=2";
        assert_eq!(daemon_url(request, daemon).as_deref(), Some("https://mac.local:7421/loopback/5173/assets/app.js?v=2"));
        assert_eq!(daemon_url("wheel-page://pages/artifacts/p1/", daemon), None);
    }

    #[test]
    fn the_daemon_address_drops_the_daemons_token_and_the_pages_fragment() {
        let got = daemon_url("wheel-loopback://localhost:5173#top", "ws://mac.local:7420/ws?token=t");
        assert_eq!(got.as_deref(), Some("http://mac.local:7420/loopback/5173/"));
        assert_eq!(daemon_url("wheel-loopback://evil.test:5173/", "ws://mac.local:7420/ws"), None);
        assert_eq!(daemon_url("wheel-loopback://localhost/", "ws://mac.local:7420/ws").as_deref(), None);
    }

    #[test]
    fn a_wheeld_loopback_url_is_the_macs_page_on_the_pages_host() {
        let page = "wheel-loopback://127.0.0.1:5173/app";
        let url = "https://mac.local:7421/loopback/5173/assets/app.js?v=2";
        assert_eq!(mac_page_of(page, url).as_deref(), Some("http://127.0.0.1:5173/assets/app.js?v=2"));
        assert_eq!(mac_page_of(page, "https://mac.local:7421/loopback/3000").as_deref(), Some("http://127.0.0.1:3000/"));
        assert_eq!(mac_page_of(page, "https://mac.local:7421/loopback/3000/").as_deref(), Some("http://127.0.0.1:3000/"));
        assert_eq!(mac_page_of(page, "https://mac.local:7421/loopback/x/a"), None);
        assert_eq!(mac_page_of(page, "https://mac.local:7421/loopback/"), None);
        assert_eq!(mac_page_of(page, "https://mac.local:7421/other/3000/a"), None);
        assert_eq!(mac_page_of("not a url", url).as_deref(), Some("http://localhost:5173/assets/app.js?v=2"));
    }

    #[test]
    fn a_loopback_page_reaches_any_loopback_port_and_nothing_else_does() {
        let allowed = |url: &str, doc: Option<&str>, origin: Option<&str>, method: &str| request_allowed(url, doc, origin, method);
        assert!(allowed(B, Some(A), None, "GET"));
        assert!(allowed(B, Some(A), None, "HEAD"));
        assert!(allowed(B, Some(A), Some("wheel-loopback://localhost:5173"), "POST"));
        assert!(allowed(B, Some(A), Some("wheel-loopback://127.0.0.1:8080"), "DELETE"));
        assert!(!allowed(B, Some(A), None, "POST"));
        assert!(!allowed(B, Some(A), None, "PUT"));
        assert!(allowed("wheel-loopback://localhost:5173/form", Some(A), None, "POST"));
        assert!(!allowed(B, Some("https://example.com/"), None, "GET"));
        assert!(!allowed(B, None, None, "GET"));
        assert!(!allowed(B, Some(A), Some("https://evil.test"), "GET"));
        assert!(!allowed(B, Some(A), Some("null"), "GET"));
        assert!(!allowed("https://example.com/", Some(A), None, "GET"));
    }

    #[test]
    fn origins_and_sites_compare_as_a_browser_compares() {
        assert!(same_origin("wheel-loopback://localhost:80/a", "wheel-loopback://LOCALHOST/b"));
        assert!(!same_origin(A, B));
        assert_eq!(site(A).as_deref(), Some("localhost"));
        assert_eq!(site(A), site(B));
        assert_eq!(site("wheel-loopback://127.0.0.1:3000/").as_deref(), Some("127.0.0.1"));
        assert_eq!(site("https://localhost/"), None);
    }

    #[test]
    fn same_site_decides_which_cookies_go() {
        let contexts = [Context::SameSite, Context::CrossSiteNavigation, Context::CrossSite];
        let allows = |policy: Option<&str>| contexts.map(|c| cookies::same_site_allows(policy, c));
        assert_eq!(allows(Some("strict")), [true, false, false]);
        assert_eq!(allows(Some("lax")), [true, true, false]);
        assert_eq!(allows(None), [true, true, true]);
        assert_eq!(allows(Some("none")), [true, true, true]);
    }

    #[test]
    fn a_revalidation_needs_no_preflight() {
        let kept = Validators::of(&h(&[("ETag", "\"v1\""), ("Last-Modified", "Wed, 21 Oct 2015 07:28:00 GMT")]));
        assert!(kept.is_some());
        assert_eq!(Validators::of(&h(&[("Content-Type", "text/plain")])), None);
        let reload = h(&[
            ("Cache-Control", "max-age=0"),
            ("If-None-Match", "\"v1\""),
            ("If-Modified-Since", "Wed, 21 Oct 2015 07:28:00 GMT"),
            ("Origin", "wheel-loopback://localhost:5173"),
        ]);
        assert!(!needs_preflight("GET", &page_headers(&reload, kept.as_ref())));
        assert!(needs_preflight("GET", &page_headers(&reload, None)));
        let own = h(&[("Cache-Control", "max-age=0"), ("If-None-Match", "\"v2\"")]);
        assert_eq!(unsafe_header_names(&page_headers(&own, kept.as_ref())), ["cache-control", "if-none-match"]);
        assert_eq!(without_body(&h(&[("Content-Type", "application/json"), ("X-A", "1")])), h(&[("X-A", "1")]));
    }

    #[test]
    fn origins_map_to_the_macs() {
        assert_eq!(page_origin(B).as_deref(), Some("wheel-loopback://localhost:3000"));
        assert_eq!(page_origin("wheel-loopback://LOCALHOST:80/").as_deref(), Some("wheel-loopback://localhost:80"));
        assert_eq!(page_origin("https://localhost:3000/"), None);
        assert_eq!(mac_origin("wheel-loopback://localhost:5173").as_deref(), Some("http://localhost:5173"));
        assert_eq!(mac_origin("wheel-loopback://127.0.0.1:80").as_deref(), Some("http://127.0.0.1"));
        assert_eq!(mac_origin("wheel-loopback://[::1]:3000").as_deref(), Some("http://[::1]:3000"));
        assert_eq!(mac_origin("wheel-loopback://localhost:5173/x"), None);
        assert_eq!(mac_origin("wheel-loopback://evil.test:5173"), None);
        assert_eq!(mac_origin("https://localhost:5173"), None);
        assert_eq!(mac_origin("null"), None);
    }

    #[test]
    fn only_an_unsafe_method_or_header_needs_a_preflight() {
        let engine = [
            ("Accept", "*/*"),
            ("Origin", "wheel-loopback://localhost:5173"),
            ("Referer", "wheel-loopback://localhost:5173/"),
            ("User-Agent", "Mozilla/5.0 (iPhone)"),
        ];
        let engine_h = h(&engine);
        assert!(!needs_preflight("GET", &engine_h));
        assert!(!needs_preflight("POST", &merged(&engine, &[("Content-Type", "text/plain;charset=UTF-8")])));
        assert!(!needs_preflight("GET", &h(&[("Range", "bytes=0-99")])));
        assert!(needs_preflight("PUT", &engine_h));
        assert!(needs_preflight("POST", &h(&[("Content-Type", "application/json")])));
        assert!(needs_preflight("GET", &h(&[("Range", "bytes=9-1")])));
        assert!(needs_preflight("GET", &h(&[("Accept", "a(b)")])));
        assert_eq!(
            unsafe_header_names(&merged(&engine, &[("X-Token", "1"), ("Content-Type", "application/json")])),
            ["content-type", "x-token"]
        );
        assert_eq!(
            preflight_headers("PUT", &h(&[("X-B", "1"), ("x-a", "2")])),
            h(&[("Access-Control-Request-Method", "PUT"), ("Access-Control-Request-Headers", "x-a,x-b")])
        );
        assert_eq!(preflight_headers("DELETE", &engine_h), h(&[("Access-Control-Request-Method", "DELETE")]));
    }

    #[test]
    fn safelisted_values_over_1024_bytes_count_as_unsafe() {
        let long = "a".repeat(100);
        let many: Vec<(String, String)> = (0..12).map(|_| ("Accept-Language".to_string(), long.clone())).collect();
        // One name repeated: 12 * 100 bytes of safelisted values is past the limit.
        assert_eq!(unsafe_header_names(&many), ["accept-language"]);
        assert!(unsafe_header_names(&many[..10]).is_empty());
    }

    #[test]
    fn a_preflight_allows_only_what_its_answer_names() {
        let origin = "http://localhost:5173";
        let custom = [("X-Token", "1")];
        let refusal = |answer: &[(&str, &str)], status: u16, method: &str, headers: &[(&str, &str)], credentials: bool| {
            preflight_refusal(status, &h(answer), origin, method, &h(headers), credentials)
        };
        let ok = |answer: &[(&str, &str)]| refusal(answer, 204, "GET", &custom, false);
        let allows = [("Access-Control-Allow-Origin", origin), ("Access-Control-Allow-Headers", "X-Token, Content-Type")];
        assert_eq!(ok(&allows), None);
        assert_eq!(refusal(&allows, 404, "GET", &custom, false).as_deref(), Some("the preflight answered 404"));
        assert_eq!(ok(&[]).as_deref(), Some("Access-Control-Allow-Origin is missing, not http://localhost:5173"));
        assert!(ok(&[("Access-Control-Allow-Origin", "http://localhost:9999"), ("Access-Control-Allow-Headers", "x-token")]).is_some());
        assert_eq!(
            ok(&[("Access-Control-Allow-Origin", origin)]).as_deref(),
            Some("Access-Control-Allow-Headers does not allow x-token")
        );
        assert_eq!(ok(&[("access-control-allow-origin", "*"), ("access-control-allow-headers", "*")]), None);
        let star = [("Access-Control-Allow-Origin", "*"), ("Access-Control-Allow-Headers", "*")];
        assert!(refusal(&star, 204, "GET", &[("Authorization", "x")], false).is_some());
        // Methods: a safelisted one needs no listing; any other does, and `*` covers it only without credentials.
        let origin_only = [("Access-Control-Allow-Origin", origin)];
        assert_eq!(refusal(&origin_only, 204, "POST", &[], false), None);
        assert_eq!(
            refusal(&origin_only, 204, "PUT", &[], false).as_deref(),
            Some("Access-Control-Allow-Methods does not allow PUT")
        );
        let put = [("Access-Control-Allow-Origin", origin), ("Access-Control-Allow-Methods", "GET, PUT")];
        assert_eq!(refusal(&put, 204, "PUT", &[], false), None);
        let any = [("Access-Control-Allow-Origin", origin), ("Access-Control-Allow-Methods", "*")];
        assert_eq!(refusal(&any, 204, "PUT", &[], false), None);
        // Credentials: an exact origin and Allow-Credentials, and no wildcard.
        let credentialed = [
            ("Access-Control-Allow-Origin", origin),
            ("Access-Control-Allow-Credentials", "true"),
            ("Access-Control-Allow-Headers", "x-token"),
        ];
        assert_eq!(refusal(&credentialed, 204, "GET", &custom, true), None);
        assert_eq!(
            refusal(&allows, 204, "GET", &custom, true).as_deref(),
            Some("Access-Control-Allow-Credentials is not true")
        );
        let wild_origin = [
            ("Access-Control-Allow-Origin", "*"),
            ("Access-Control-Allow-Credentials", "true"),
            ("Access-Control-Allow-Headers", "x-token"),
        ];
        assert!(refusal(&wild_origin, 204, "GET", &custom, true).is_some());
        let wild_headers = [
            ("Access-Control-Allow-Origin", origin),
            ("Access-Control-Allow-Credentials", "true"),
            ("Access-Control-Allow-Headers", "*"),
        ];
        assert!(refusal(&wild_headers, 204, "GET", &custom, true).is_some());
    }

    #[test]
    fn the_answer_names_the_pages_own_origin() {
        let page = "wheel-loopback://localhost:5173";
        let mac = "http://localhost:5173";
        assert_eq!(
            page_answer(&h(&[("Access-Control-Allow-Origin", mac), ("X", "1")]), mac, page),
            h(&[("Access-Control-Allow-Origin", page), ("X", "1")])
        );
        assert_eq!(
            page_answer(&h(&[("access-control-allow-origin", "*")]), mac, page),
            h(&[("access-control-allow-origin", "*")])
        );
        assert_eq!(
            page_answer(&h(&[("Access-Control-Allow-Origin", "http://127.0.0.1:5173")]), mac, page),
            h(&[("Access-Control-Allow-Origin", "http://127.0.0.1:5173")])
        );
    }

    #[test]
    fn a_cookie_goes_where_a_browser_sends_it() {
        assert!(cookies::carries("example.com", "example.com"));
        assert!(cookies::carries(".example.com", "www.example.com"));
        assert!(cookies::carries("Example.COM", "example.com"));
        assert!(!cookies::carries("example.com", "badexample.com"));
        assert!(!cookies::carries("www.example.com", "example.com"));
        assert!(!cookies::carries("example.com", "www.example.com"));
        assert!(!cookies::carries(".example.com", "badexample.com"));
        assert!(cookies::path_matches("/", "/anything"));
        assert!(cookies::path_matches("/app", "/app"));
        assert!(cookies::path_matches("/app", "/app/x"));
        assert!(cookies::path_matches("/app/", "/app/x"));
        assert!(!cookies::path_matches("/app", "/application"));
        assert!(!cookies::path_matches("/app", "/"));
        assert!(cookies::carries("localhost", "localhost"));
        assert!(!cookies::carries("", "localhost"));
    }
}
