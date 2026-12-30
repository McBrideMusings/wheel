#if os(macOS)
import AppKit
import SwiftUI
import Testing
import WebKit
import WheelKit
@testable import WheelUI

@MainActor @Suite(.timeLimit(.minutes(5))) struct ArtifactEmbedTests {
    /// A restarted wheeld gives an embed another page id, which opens in a new web view: the pane shows that one, never the
    /// closed one with the old page.
    @Test func anotherPageIdPutsItsWebViewOnScreen() async throws {
        var asked: [UInt64] = []
        var req: UInt64 = 0
        let embeds = ArtifactEmbeds(daemon: PageDaemon(), send: { if case let .pluginEmbed(req?, _, _) = $0 { asked.append(req) } }, nextReq: { req += 1; return req })
        let host = NSHostingView(rootView: embeds.view(pane: "p1", name: "site", cwd: "/tmp").frame(width: 200, height: 200))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 200, height: 200), styleMask: [.borderless], backing: .buffered, defer: true)
        window.contentView = host
        func web(in view: NSView) -> WKWebView? { view as? WKWebView ?? view.subviews.lazy.compactMap(web).first }
        func shown(_ id: String) async throws -> WKWebView? {
            for _ in 0..<200 {
                host.layoutSubtreeIfNeeded()
                if let view = web(in: host), view.url?.absoluteString.contains("/artifacts/\(id)/") == true { return view }
                try await Task.sleep(nanoseconds: 20_000_000)
            }
            return nil
        }
        for _ in 0..<200 where asked.isEmpty { host.layoutSubtreeIfNeeded(); try await Task.sleep(nanoseconds: 20_000_000) }
        embeds.handle(.pluginEmbed(req: try #require(asked.last), pane: "p1", artifact: "site", scope: .project, id: "e1"))
        let first = try #require(try await shown("e1"))

        embeds.connected()
        embeds.handle(.pluginEmbed(req: try #require(asked.last), pane: "p1", artifact: "site", scope: .project, id: "e2"))
        let second = try #require(try await shown("e2"), "the pane still shows \(web(in: host)?.url?.absoluteString ?? "nothing")")
        #expect(first !== second)
    }
}
#endif
