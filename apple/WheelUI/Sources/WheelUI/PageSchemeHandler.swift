import Foundation
import WebKit
import WheelKit

/// Where the daemon is and the token it wants; set at each connect and shared by every web pane.
/// `pairing` is set when the daemon is a remote listener with a self-signed certificate, so the
/// handler's requests pin it.
@MainActor
public final class PageDaemon {
    public var url: URL?
    public var token: String?
    public var pairing: Pairing?
    /// Set while the connected wheeld offers `page_watch`: a page's `.wheel/events` stream is answered from the
    /// connection's `pageData` instead of a request of its own.
    public var feed: PageFeed?
    /// The id this client keeps the wheeld under, fixed when it paired; its web pages keep their
    /// cookies and site data apart by it.
    public var server: String?
    /// The wheeld's `links.schemes`: what a page's link may open besides `systemMayOpen`'s own list.
    public var linkSchemes = ""

    public init() {}

    /// Whether a link a page tapped may be handed to the system.
    public func mayOpen(_ link: URL) -> Bool {
        let allowed = systemMayOpen(url: link.absoluteString, added: linkSchemes)
        if !allowed { UILog.info("refused a \(link.scheme ?? "?"): link to the system") }
        return allowed
    }

    /// Where this wheeld's browser panes and embedded web pages keep cookies and site data.
    public var siteStore: WKWebsiteDataStore {
        server.map { WKWebsiteDataStore(forIdentifier: WebPanes.siteStore(server: $0)) } ?? .default()
    }

    /// The address the phone's own browser opens `page` at (`BrowserPanes.externalPage`).
    public func externalPage(_ page: URL) -> URL? {
        guard let pairing else { return page }
        return BrowserPanes.externalPage(page, daemon: HostAddress(pairing))
    }
}

/// Answers one web pane's requests under `WebPanes.scheme` by fetching them from the daemon with the
/// token in a header, for that pane's own folder only. The page's origin is the scheme and a fixed
/// host, so its `localStorage` stays with it when the daemon comes back on another port. Made with
/// `loopback`, it answers a browser pane's requests under `BrowserPanes.loopbackScheme` instead,
/// from the daemon's `/loopback/<port>/`, which reaches the Mac's loopback page the pane is on and
/// any other loopback port wheeld forwards, a request to another port held to CORS (`LoopbackCORS`).
@MainActor
public final class PageSchemeHandler: NSObject, WKURLSchemeHandler {
    private let pane: String
    private let daemon: PageDaemon
    private let loopback: Bool
    /// What the page's requests are part of, told of each document's status and each request that got no answer.
    public var load: PageLoad?
    /// A loopback response came back (it may have set cookies): its owner refreshes the page's
    /// `document.cookie` from the store.
    public var onCookies: (() -> Void)?

    /// The Mac's page a wheeld `/loopback/<port>/<path>?<query>` URL stands for, on the host
    /// `page` (a `wheel-loopback` page) names.
    static func macPage(of page: URL) -> @Sendable (URL) -> URL? {
        let host = page.host?.lowercased() ?? "localhost"
        return { url in
            var c = URLComponents(url: url, resolvingAgainstBaseURL: false)
            let parts = (c?.percentEncodedPath ?? "").split(separator: "/", maxSplits: 2, omittingEmptySubsequences: false)
            guard parts.count >= 3, parts[1] == "loopback", let port = Int(parts[2].split(separator: "/").first ?? "") else { return nil }
            let rest = parts[2].drop(while: { $0 != "/" })
            c?.scheme = "http"
            c?.host = host
            c?.port = port
            c?.percentEncodedPath = rest.isEmpty ? "/" : String(rest)
            return c?.url
        }
    }

    public init(pane: String, daemon: PageDaemon, loopback: Bool = false) {
        self.pane = pane
        self.daemon = daemon
        self.loopback = loopback
    }

    /// A remote daemon's connection pins its certificate through Network.framework, because App
    /// Transport Security refuses URLSession `https://` to a non-loopback address with a
    /// self-signed certificate (-1200). A loopback daemon uses a plain URLSession.
    private enum Transport {
        case plain(URLSession)
        case pinned(PinnedHTTP)

        var isPinned: Bool {
            if case .pinned = self { return true }
            return false
        }
    }

    private var pinned: PinnedHTTP?
    private var plainSession: URLSession?
    private var plain: URLSession {
        if let plainSession { return plainSession }
        // No cookie jar and no cache: the token travels in a header, and a reload after a file
        // changed must reach the daemon.
        let config = URLSessionConfiguration.ephemeral
        config.httpCookieStorage = nil
        config.requestCachePolicy = .reloadIgnoringLocalCacheData
        let session = URLSession(configuration: config)
        plainSession = session
        return session
    }
    /// `close` ran: the web view is going away, and a request it still starts is refused.
    private var closed = false

    /// Ends every request this handler answers and its connections to the daemon, for a web view that is going away.
    /// WebKit calls `webView(_:stop:)` only when the page itself stops a request; a view that is removed and released
    /// never does, so without this a page's event stream stays open to wheeld for as long as the app runs.
    public func close() {
        closed = true
        let work = running.values.map(\.work)
        running = [:]
        work.forEach { $0.cancel() }
        plainSession?.invalidateAndCancel()
        plainSession = nil
        pinned = nil
    }

    /// Ends the page `web` shows and every request its page handlers answer (`close`). Call it before a web view whose
    /// scheme a `PageSchemeHandler` answers is dropped.
    public static func close(_ web: WKWebView) {
        web.stopLoading()
        for scheme in [WebPanes.scheme, BrowserPanes.loopbackScheme] {
            (web.configuration.urlSchemeHandler(forURLScheme: scheme) as? PageSchemeHandler)?.close()
        }
    }

    /// Requests in flight, the event streams included.
    var runningCount: Int { running.count }

    private func currentTransport() -> Transport {
        guard let pairing = daemon.pairing else { return .plain(plain) }
        if let pinned, pinned.pinnedTo == pairing { return .pinned(pinned) }
        let client = PinnedHTTP(pairing: pairing) {
            Task { @MainActor in UILog.info("web page request refused: certificate does not match the pinned fingerprint") }
        }
        pinned = client
        return .pinned(client)
    }

    private struct Reply {
        let status: Int
        let headers: [String: String]
        let body: AsyncThrowingStream<Data, Error>
    }

    /// The cookies of a loopback page's requests: `store` holds them as the Mac's page would
    /// (http, its own host and path), and `mac` turns a wheeld `/loopback/<port>/…` URL into the
    /// Mac's page it stands for. `credentials` is false when the page asked for none (WebKit's
    /// `httpShouldHandleCookies`: `credentials: 'omit'`, or a cross-origin request without
    /// `'include'`); such a request carries no cookie and keeps none it is sent.
    /// `context` is how the request stands to the page that sends it, which each cookie's
    /// `SameSite` is weighed against.
    struct Jar {
        let store: WKWebsiteDataStore
        let mac: @Sendable (URL) -> URL?
        let credentials: Bool
        let context: CookieMatch.Context
    }

    /// A request to another origin than its page's, held to CORS on every hop: the page's Mac
    /// `origin`, whether it asked for `credentials`, and the `headers` the page set.
    struct Cross {
        let origin: String
        let credentials: Bool
        var headers: [String: String]
    }

    /// Why CORS refused a request, as phone.log says it.
    struct Refusal: LocalizedError {
        let why: String
        var errorDescription: String? { why }
    }

    /// Sends `request` and returns its head with the body as a stream. A streaming response
    /// (the page's event stream) arrives a line at a time; any other body whole. With `jar` (a
    /// loopback page) every hop of a redirect carries the store's cookies for its page and keeps
    /// the ones it sets, as a browser does, so a login that answers 302 with its cookie stays.
    /// With `cross`, each hop that is not a simple request is sent only after its own preflight
    /// allows it (WebKit sends none for a custom scheme), and each redirect passes the CORS check
    /// before it is followed, as the Fetch standard's redirect fetch runs them again.
    @MainActor
    private static func fetch(_ request: URLRequest, over transport: Transport, streaming: Bool, jar: Jar?, cross: Cross?) async throws -> Reply {
        if jar == nil, cross == nil, case .plain = transport { return try await open(request, over: transport, streaming: streaming, follow: true) }
        // URLSession follows redirects itself unless told not to (the daemon sends a 308 for a
        // folder without its trailing slash); here they are followed to the same host only.
        var next = request
        var cross = cross
        for _ in 0..<6 {
            if let cross, let url = next.url {
                let method = next.httpMethod ?? "GET"
                if LoopbackCORS.needsPreflight(method: method, headers: cross.headers) {
                    // A preflight is never redirected and carries no cookie.
                    var preflight = URLRequest(url: url)
                    preflight.httpMethod = "OPTIONS"
                    for (name, value) in LoopbackCORS.preflightHeaders(method: method, headers: cross.headers) {
                        preflight.setValue(value, forHTTPHeaderField: name)
                    }
                    preflight.setValue("*/*", forHTTPHeaderField: "Accept")
                    for name in ["Authorization", LoopbackCORS.originHeader, LoopbackCORS.hostHeader] {
                        preflight.setValue(next.value(forHTTPHeaderField: name), forHTTPHeaderField: name)
                    }
                    let answer = try await open(preflight, over: transport, streaming: false, follow: false)
                    for try await _ in answer.body {}
                    if let why = LoopbackCORS.preflightRefusal(status: answer.status, answer: answer.headers, origin: cross.origin,
                                                               method: method, headers: cross.headers, credentials: cross.credentials) {
                        throw Refusal(why: "refused by its preflight: \(why)")
                    }
                }
            }
            if let jar, jar.credentials, let url = next.url, let page = jar.mac(url) {
                next.setValue(await LoopbackCookies.cookieHeader(for: page, in: jar.context, store: jar.store), forHTTPHeaderField: "Cookie")
            }
            let head = try await open(next, over: transport, streaming: streaming, follow: false)
            if let jar, jar.credentials, let url = next.url, let page = jar.mac(url),
               let set = head.headers.first(where: { $0.key.lowercased() == "set-cookie" })?.value {
                await LoopbackCookies.keepCookies([set], for: page, store: jar.store)
            }
            guard [301, 302, 303, 307, 308].contains(head.status),
                  let location = head.headers.first(where: { $0.key.lowercased() == "location" })?.value,
                  let from = next.url, let target = URL(string: location, relativeTo: from)?.absoluteURL,
                  target.host() == from.host(), target.port == from.port else {
                return head
            }
            if let cross, let why = LoopbackCORS.originRefusal(answer: head.headers, origin: cross.origin, credentials: cross.credentials) {
                throw Refusal(why: "refused at its redirect: \(why)")
            }
            next.url = target
            if head.status == 303 || ((head.status == 301 || head.status == 302) && next.httpMethod == "POST") {
                next.httpMethod = "GET"
                next.httpBody = nil
                for name in ["Content-Type", "Content-Encoding", "Content-Language", "Content-Location"] {
                    next.setValue(nil, forHTTPHeaderField: name)
                }
                if let kept = cross?.headers { cross?.headers = LoopbackCORS.withoutBody(kept) }
            }
        }
        throw URLError(.httpTooManyRedirects)
    }

    /// One request and its answer, a redirect included unless `follow` (URLSession only).
    private static func open(_ request: URLRequest, over transport: Transport, streaming: Bool, follow: Bool) async throws -> Reply {
        switch transport {
        case let .pinned(client):
            let (head, body) = try await client.open(request, lasting: streaming)
            return Reply(status: head.status, headers: head.headers, body: body)
        case let .plain(session):
            let delegate: URLSessionTaskDelegate? = follow ? nil : Unredirected()
            let response: URLResponse
            let body: AsyncThrowingStream<Data, Error>
            if streaming {
                (response, body) = try await Arriving.open(request, on: session, follow: follow)
            } else {
                let (data, answered) = try await session.data(for: request, delegate: delegate)
                response = answered
                body = AsyncThrowingStream { continuation in
                    continuation.yield(data)
                    continuation.finish()
                }
            }
            guard let http = response as? HTTPURLResponse else { throw URLError(.badServerResponse) }
            var headers: [String: String] = [:]
            for (name, value) in http.allHeaderFields {
                if let name = name as? String, let value = value as? String { headers[name] = value }
            }
            return Reply(status: http.statusCode, headers: headers, body: body)
        }
    }
    /// What a page puts in `Accept` for a response that never ends (`.wheel/stream.js`).
    static let liveStream = "application/vnd.wheel.stream"
    private var running: [ObjectIdentifier: (serial: Int, work: Task<Void, Never>)] = [:]
    private var serial = 0
    /// The validators of the last answer for each loopback page, to tell the headers WebKit adds
    /// when it revalidates one (`LoopbackCORS.pageHeaders`) from the page's own.
    private var validators: [URL: LoopbackCORS.Validators] = [:]
    /// The page that started each loopback navigation not started by the browser itself, for the
    /// `SameSite` of the navigation's cookies; `navigation(to:from:)` records it.
    private var initiators: [URL: URL] = [:]

    /// The main frame is about to load `url`, started by the page `from`, or by the browser itself
    /// (an address typed, an agent's `open`, back or reload) when nil.
    public func navigation(to url: URL, from: URL?) {
        initiators[url] = from
    }

    /// Headers the page's own request carries that the daemon must not see: any `Origin` makes it
    /// refuse the request as a browser's, so a loopback page's goes in `LoopbackCORS.originHeader`,
    /// which the page itself never sets.
    private static let dropped: Set<String> = ["origin", "referer", "host", "cookie", "authorization",
                                               LoopbackCORS.originHeader.lowercased(), LoopbackCORS.hostHeader.lowercased()]

    /// WebKit hands a request's body over as a stream.
    private static func drain(_ stream: InputStream) -> Data {
        stream.open()
        defer { stream.close() }
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 16384)
        while stream.hasBytesAvailable {
            let count = stream.read(&buffer, maxLength: buffer.count)
            if count <= 0 { break }
            data.append(buffer, count: count)
        }
        return data
    }

    public func webView(_ webView: WKWebView, start task: any WKURLSchemeTask) {
        let key = ObjectIdentifier(task)
        let page = task.request.url
        guard !closed else {
            task.didFailWithError(URLError(.cancelled))
            return
        }
        guard let page, let address = daemon.url, let token = daemon.token else {
            UILog.info("web pane \(pane) request refused: no daemon address or token yet")
            task.didFailWithError(URLError(.cannotConnectToHost))
            return
        }
        let origin = task.request.value(forHTTPHeaderField: "Origin")
        let method = task.request.httpMethod ?? "GET"
        if loopback, !BrowserPanes.loopbackRequestAllowed(page, document: task.request.mainDocumentURL, origin: origin, method: method) {
            UILog.info("browser pane \(pane) request refused: \(WebPanes.withoutQuery(page)) asked by a page not on the Mac's loopback (origin \(origin ?? "none"))")
            task.didFailWithError(URLError(.noPermissionsToReadFile))
            return
        }
        // An artifact's page reaches its own folder and its pane's data directory; a loopback page
        // reaches the Mac's loopback port it is on. Nothing else the token opens.
        let target = loopback
            ? BrowserPanes.loopbackDaemonURL(for: page, daemon: address)
            : WebPanes.daemonURL(for: page, daemon: address, pane: pane)
        guard let target else {
            UILog.info("web pane \(pane) request refused outside its folder: \(WebPanes.withoutQuery(page))")
            task.didFailWithError(URLError(.noPermissionsToReadFile))
            return
        }
        var request = URLRequest(url: target)
        request.httpMethod = task.request.httpMethod
        request.httpBody = task.request.httpBody ?? task.request.httpBodyStream.map(Self.drain)
        for (name, value) in task.request.allHTTPHeaderFields ?? [:] where !Self.dropped.contains(name.lowercased()) {
            request.setValue(value, forHTTPHeaderField: name)
        }
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        // The page's origin as the Mac names it, for the program to see as `Origin`; a request to
        // another origin than the page's is cross-origin, and one that is not simple waits for
        // the program to allow it in a preflight, which WebKit does not send for a custom scheme.
        // The program sees the host the page named (`localhost`, `127.0.0.1`) as the Mac's browser
        // sends it.
        if loopback, let host = page.host?.lowercased() { request.setValue(host, forHTTPHeaderField: LoopbackCORS.hostHeader) }
        let cors = loopback ? origin.flatMap { o in LoopbackCORS.macOrigin(o).map { (page: o, mac: $0) } } : nil
        if let cors { request.setValue(cors.mac, forHTTPHeaderField: LoopbackCORS.originHeader) }
        let credentials = task.request.httpShouldHandleCookies
        let asked = LoopbackCORS.pageHeaders(task.request.allHTTPHeaderFields ?? [:], revalidating: validators[page])
        let cross = cors.flatMap { cors in
            LoopbackCORS.pageOrigin(of: page).flatMap(LoopbackCORS.macOrigin) == cors.mac
                ? nil : Cross(origin: cors.mac, credentials: credentials, headers: asked)
        }
        // `SameSite`: a subresource weighs its site against the main document's; a top-level
        // navigation against the page that started it, or none when the browser did.
        let document = task.request.mainDocumentURL
        let navigating = document == page
        let from: URL? = navigating ? (initiators.removeValue(forKey: page) ?? page) : document
        let context: CookieMatch.Context = from.flatMap(LoopbackCORS.site(of:)) == LoopbackCORS.site(of: page)
            ? .sameSite : (navigating && method == "GET" ? .crossSiteNavigation : .crossSite)
        let shown = WebPanes.withoutQuery(page)
        let pane = pane
        // The page's own event stream rides the app's connection when wheeld offers it (`PageFeed`).
        let feed = !loopback && target.path == "/artifacts/\(pane)/.wheel/events" ? daemon.feed : nil
        let transport = currentTransport()
        let sent = request
        // A loopback page's cookies live in the web view's store as the Mac's page would hold them
        // (http, same host and path); WebKit adds none to a custom scheme's request nor keeps the
        // ones its response sets, so the handler does both.
        let jar = loopback && target.path.hasPrefix("/loopback/")
            ? Jar(store: webView.configuration.websiteDataStore, mac: Self.macPage(of: page), credentials: credentials, context: context) : nil
        serial += 1
        let mine = serial
        let loading = load?.loading
        // The page's event stream, any `EventSource` a loopback page opens (it asks for
        // `text/event-stream`) and a live stream (`.wheel/stream.js` asks for its type)
        // never complete, so they are handed over as they arrive; every other response is
        // held whole so its length is known.
        let accept = sent.value(forHTTPHeaderField: "Accept") ?? ""
        let streaming = target.path.hasSuffix("/.wheel/events")
            || accept.contains("text/event-stream") || accept.contains(Self.liveStream)
        let work = Task { @MainActor [weak self] in
            defer { if self?.running[key]?.serial == mine { self?.running.removeValue(forKey: key) } }
            do {
                guard !Task.isCancelled else { return }
                let reply: Reply
                if let feed {
                    UILog.info("web pane \(pane) page \(shown) requested on the app's connection")
                    reply = Reply(status: 200, headers: ["Content-Type": "text/event-stream", "Cache-Control": "no-store"],
                                  body: feed.events(pane))
                } else {
                    do {
                        UILog.info("web pane \(pane) page \(shown) requested \(transport.isPinned ? "through the pinned connection" : "over URLSession")")
                        reply = try await Self.fetch(sent, over: transport, streaming: streaming, jar: jar, cross: cross)
                    } catch let refusal as Refusal {
                        guard !Task.isCancelled else { return }
                        UILog.info("browser pane \(pane) \(method) \(shown) from \(cross?.origin ?? "-") \(refusal.why)")
                        task.didFailWithError(URLError(.noPermissionsToReadFile))
                        return
                    }
                }
                if self?.loopback == true, let kept = LoopbackCORS.Validators(answer: reply.headers) {
                    if self?.validators.count ?? 0 >= 512 { self?.validators.removeAll() }
                    self?.validators[page] = kept
                }
                var held = Data()
                if !streaming {
                    for try await chunk in reply.body { held.append(chunk) }
                }
                guard !Task.isCancelled else { return }
                // 502 is wheeld saying nothing listens on the program's port, a connection refused to a page that reached
                // it directly: an EventSource tries again after that, and never after a status.
                if reply.status == 502, accept.contains("text/event-stream") { throw URLError(.cannotConnectToHost) }
                var headers = cors.map { LoopbackCORS.pageAnswer(reply.headers, origin: $0.mac, pageOrigin: $0.page) } ?? reply.headers
                if jar?.credentials == true { self?.onCookies?() }
                // The body is delivered inflated and unframed, so its encoding and framing no longer apply.
                for name in headers.keys where ["content-encoding", "transfer-encoding", "connection"].contains(name.lowercased()) {
                    headers.removeValue(forKey: name)
                }
                for name in headers.keys where name.lowercased() == "content-length" { headers.removeValue(forKey: name) }
                if !streaming { headers["Content-Length"] = String(held.count) }
                guard let answer = HTTPURLResponse(url: page, statusCode: reply.status, httpVersion: "HTTP/1.1", headerFields: headers) else {
                    task.didFailWithError(URLError(.badServerResponse))
                    return
                }
                UILog.info("web pane \(pane) page \(shown) -> \(reply.status), \(streaming ? "streaming" : "\(held.count) bytes")")
                if task.request.mainDocumentURL == page { self?.load?.status = reply.status }
                task.didReceive(answer)
                if streaming, !(answer.value(forHTTPHeaderField: "Content-Type") ?? "").hasPrefix("text/event-stream") {
                    for try await chunk in reply.body {
                        guard !Task.isCancelled else { return }
                        task.didReceive(chunk)
                    }
                    guard !Task.isCancelled else { return }
                } else if streaming {
                    // Flushing at every newline sends whole lines, so a page never sees half of one.
                    var pending = Data()
                    for try await chunk in reply.body {
                        guard !Task.isCancelled else { return }
                        pending.append(chunk)
                        if let last = pending.lastIndex(of: 0x0A) {
                            task.didReceive(Data(pending[pending.startIndex...last]))
                            pending.removeSubrange(pending.startIndex...last)
                        }
                    }
                    guard !Task.isCancelled else { return }
                    if !pending.isEmpty { task.didReceive(pending) }
                } else {
                    task.didReceive(held)
                }
                task.didFinish()
            } catch {
                guard !Task.isCancelled else { return }
                UILog.info("web pane \(pane) page \(shown) failed: \(WebPanes.describe(error))")
                if let loading, !streaming { self?.load?.lost(in: loading) }
                task.didFailWithError(error)
            }
        }
        running[key] = (mine, work)
    }

    public func webView(_ webView: WKWebView, stop task: any WKURLSchemeTask) {
        running.removeValue(forKey: ObjectIdentifier(task))?.work.cancel()
    }
}

/// A response's body in the pieces the network brings it in: `URLSession.bytes` gives single bytes,
/// with no way to tell where what has arrived ends.
private final class Arriving: NSObject, URLSessionDataDelegate, Sendable {
    private let follow: Bool
    private let head: AsyncThrowingStream<URLResponse, Error>.Continuation
    private let pieces: AsyncThrowingStream<Data, Error>.Continuation

    private init(follow: Bool, head: AsyncThrowingStream<URLResponse, Error>.Continuation,
                 pieces: AsyncThrowingStream<Data, Error>.Continuation) {
        self.follow = follow
        self.head = head
        self.pieces = pieces
    }

    static func open(_ request: URLRequest, on session: URLSession, follow: Bool) async throws -> (URLResponse, AsyncThrowingStream<Data, Error>) {
        let (arrived, pieces) = AsyncThrowingStream.makeStream(of: Data.self)
        // A stream, not a continuation: a request cancelled at once may complete before anyone waits.
        let (heads, head) = AsyncThrowingStream.makeStream(of: URLResponse.self)
        let arriving = Arriving(follow: follow, head: head, pieces: pieces)
        let task = session.dataTask(with: request)
        task.delegate = arriving
        // The task keeps `arriving` and its stream alive, so a body dropped unread ends it only
        // through the release of what the returned stream captures.
        let reader = Reader(arrived, of: task)
        let body = AsyncThrowingStream<Data, Error> { try await reader.next() }
        task.resume()
        for try await response in heads { return (response, body) }
        throw CancellationError()
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse) async -> URLSession.ResponseDisposition {
        head.yield(response)
        head.finish()
        return .allow
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        pieces.yield(data)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        head.finish(throwing: error ?? URLError(.badServerResponse))
        pieces.finish(throwing: error)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest) async -> URLRequest? { follow ? request : nil }
}

/// An `Arriving` body's one reader; releasing it ends the request.
private final class Reader: @unchecked Sendable {
    private var each: AsyncThrowingStream<Data, Error>.Iterator
    private let task: URLSessionTask

    init(_ arrived: AsyncThrowingStream<Data, Error>, of task: URLSessionTask) {
        each = arrived.makeAsyncIterator()
        self.task = task
    }

    func next() async throws -> Data? { try await each.next(isolation: #isolation) }
    deinit { task.cancel() }
}

/// Hands a redirect back instead of following it, so the scheme handler sees each hop's cookies.
private final class Unredirected: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest) async -> URLRequest? { nil }
}
