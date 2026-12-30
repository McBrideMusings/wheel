#if os(macOS)
import AppKit
import Foundation
import Testing
import WebKit
import WheelKit
@testable import WheelUI

/// A stand-in wheeld for one artifact page: `/artifacts/p1/` is a page that opens its event stream, and
/// `/artifacts/p1/.wheel/events` is that stream, held open until the client closes it. It counts the streams open now
/// and signals `changes` when that count changes. `data.js` is refused with a closed connection while `losesData` is set.
private final class StandIn: @unchecked Sendable {
    let port: UInt16
    let changes = Changes()
    private let listener: Int32
    private let lock = NSLock()
    private var open = 0
    private var opened = 0
    private var loses = false
    private var late = 0

    init() throws {
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        var addr = sockaddr_in()
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_addr.s_addr = inet_addr("127.0.0.1")
        addr.sin_port = 0
        var len = socklen_t(MemoryLayout<sockaddr_in>.size)
        _ = withUnsafePointer(to: &addr) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(fd, $0, len) } }
        listen(fd, 16)
        _ = withUnsafeMutablePointer(to: &addr) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(fd, $0, &len) } }
        listener = fd
        port = UInt16(bigEndian: addr.sin_port)
        Thread.detachNewThread { [self] in
            while true {
                let peer = accept(listener, nil, nil)
                if peer < 0 { return }
                Thread.detachNewThread { [self] in serve(peer) }
            }
        }
    }

    var losesData: Bool { get { lock.withLock { loses } } set { lock.withLock { loses = newValue } } }
    /// How many more requests for the stream are answered 502, as wheeld does while a backend's port is closed.
    var refusals: Int { get { lock.withLock { late } } set { lock.withLock { late = newValue } } }
    var streams: (open: Int, opened: Int) { lock.withLock { (open, opened) } }

    private func write(_ fd: Int32, _ text: String) {
        _ = text.utf8CString.withUnsafeBufferPointer { Darwin.write(fd, $0.baseAddress, $0.count - 1) }
    }

    private func serve(_ fd: Int32) {
        defer { close(fd) }
        var buffer = [UInt8](repeating: 0, count: 8192)
        let count = read(fd, &buffer, buffer.count)
        guard count > 0 else { return }
        let head = String(decoding: buffer[..<count], as: UTF8.self)
        if head.hasPrefix("GET /artifacts/p1/.wheel/events"), refusals > 0 {
            refusals -= 1
            write(fd, "HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/html\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        } else if head.hasPrefix("GET /artifacts/p1/.wheel/events") {
            write(fd, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\ndata: hi\n\n")
            lock.withLock { open += 1; opened += 1 }
            changes.signal()
            // Held until the client closes its end.
            while read(fd, &buffer, buffer.count) > 0 {}
            lock.withLock { open -= 1 }
            changes.signal()
        } else if head.hasPrefix("GET /artifacts/p1/data.js") {
            if losesData { return }
            write(fd, "HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        } else {
            let page = "<html><body>page<script src='data.js'></script><script>new EventSource('.wheel/events').onmessage = (e) => { document.title = e.data }</script></body></html>"
            write(fd, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: \(page.utf8.count)\r\nConnection: close\r\n\r\n\(page)")
        }
    }
}

@MainActor @Suite(.timeLimit(.minutes(5))) struct PageSchemeHandlerCloseTests {
    /// A page web view that is dropped closes its event stream to wheeld: WebKit never stops the request of a view that is
    /// only removed, so `PageSchemeHandler.close` must.
    @Test func closingThePageEndsItsEventStream() async throws {
        let server = try StandIn()
        let daemon = PageDaemon()
        daemon.url = URL(string: "ws://127.0.0.1:\(server.port)/ws")
        daemon.token = "t"
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        let handler = PageSchemeHandler(pane: "p1", daemon: daemon)
        config.setURLSchemeHandler(handler, forURLScheme: WebPanes.scheme)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 200, height: 200), styleMask: [.borderless], backing: .buffered, defer: true)
        var web: WKWebView? = WKWebView(frame: NSRect(x: 0, y: 0, width: 200, height: 200), configuration: config)
        window.contentView?.addSubview(web!)
        web!.load(URLRequest(url: WebPanes.pageURL(pane: "p1")!))
        #expect(await server.changes.until { server.streams.open == 1 }, "the page opened its event stream")

        PageSchemeHandler.close(web!)
        web!.removeFromSuperview()
        web = nil
        #expect(await server.changes.until { server.streams.open == 0 }, "the stream is still open: \(server.streams)")
        #expect(handler.runningCount == 0)
    }

    /// With a `PageFeed` the page's event stream rides the app's connection: the page opens no stream of its own to
    /// wheeld, gets each `pageData` value, and closing it stops the watch.
    @Test func aFeedCarriesThePagesEventStream() async throws {
        let server = try StandIn()
        let daemon = PageDaemon()
        daemon.url = URL(string: "ws://127.0.0.1:\(server.port)/ws")
        daemon.token = "t"
        var sent: [ClientMsg] = []
        let changes = Changes()
        let feed = PageFeed { sent.append($0); changes.signal() }
        daemon.feed = feed
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        let handler = PageSchemeHandler(pane: "p1", daemon: daemon)
        config.setURLSchemeHandler(handler, forURLScheme: WebPanes.scheme)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 200, height: 200), styleMask: [.borderless], backing: .buffered, defer: true)
        var web: WKWebView? = WKWebView(frame: NSRect(x: 0, y: 0, width: 200, height: 200), configuration: config)
        window.contentView?.addSubview(web!)
        let titled = web!.observe(\.title) { _, _ in changes.signal() }
        web!.load(URLRequest(url: WebPanes.pageURL(pane: "p1")!))
        #expect(await changes.until { sent == [.pageWatch(req: nil, pane: "p1")] }, "the page's stream watched p1: \(sent)")
        feed.handle(.pageData(pane: "p1", data: #"{"n":1}"#))
        #expect(await changes.until { web?.title == #"{"n":1}"# }, "the page got the value: \(web?.title ?? "-")")
        #expect(server.streams.opened == 0, "the page opened its own stream: \(server.streams)")

        titled.invalidate()
        PageSchemeHandler.close(web!)
        web!.removeFromSuperview()
        web = nil
        #expect(await changes.until { sent.last == .pageUnwatch(req: nil, pane: "p1") }, "the watch was not stopped: \(sent)")
        #expect(feed.streams("p1") == 0)
    }

    /// WebKit finishes a page's load when its script was lost with the connection: the embed says the page was cut off, and
    /// loads whole when it is loaded again.
    @Test func aPageThatLostItsScriptIsCutOff() async throws {
        let server = try StandIn()
        server.losesData = true
        let daemon = PageDaemon()
        daemon.url = URL(string: "ws://127.0.0.1:\(server.port)/ws")
        daemon.token = "t"
        let changes = Changes()
        var asked: UInt64?
        let embeds = ArtifactEmbeds(daemon: daemon, send: { if case let .pluginEmbed(req, _, _) = $0 { asked = req } }, nextReq: { 1 })
        let embed = ArtifactEmbed(pane: "p9", name: "site", cwd: "/tmp", daemon: daemon)
        embeds.appear(embed)
        #expect(embeds.cutOff.isEmpty, "it holds no page yet")
        embeds.handle(.pluginEmbed(req: try #require(asked), pane: "p9", artifact: "site", scope: .project, id: "p1"))
        let web = try #require(embed.web)
        let watch = web.observe(\.isLoading) { _, _ in changes.signal() }
        #expect(await changes.until { embed.load.loading == nil }, "the load never finished")
        #expect(embeds.cutOff == ["p1"])

        server.losesData = false
        #expect(embeds.reload(page: "p1"))
        #expect(await changes.until { embeds.cutOff.isEmpty }, "the second load is not whole")
        watch.invalidate()
        embed.close()
    }

    /// A page's event stream asked for while its backend's port is closed opens once the port does.
    @Test func aStreamRefusedByAClosedPortIsAskedForAgain() async throws {
        let server = try StandIn()
        server.refusals = 1
        let daemon = PageDaemon()
        daemon.url = URL(string: "ws://127.0.0.1:\(server.port)/ws")
        daemon.token = "t"
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.setURLSchemeHandler(PageSchemeHandler(pane: "p1", daemon: daemon), forURLScheme: WebPanes.scheme)
        let web = WKWebView(frame: NSRect(x: 0, y: 0, width: 200, height: 200), configuration: config)
        web.load(URLRequest(url: WebPanes.pageURL(pane: "p1")!))
        #expect(await server.changes.until { server.streams.open == 1 }, "the stream was not asked for again: \(server.streams)")
        #expect(server.refusals == 0)
        PageSchemeHandler.close(web)
    }
}
#endif
