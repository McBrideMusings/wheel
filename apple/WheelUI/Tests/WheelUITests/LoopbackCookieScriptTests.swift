#if os(macOS)
import Foundation
import Testing
import WebKit
import WheelKit
@testable import WheelUI

/// `LoopbackCookies.script` in a real web view: added once, it gives each loopback page the store's cookies before the
/// page's first script, answered through `window.prompt` as the iPhone's browser pane answers it.
@MainActor
struct LoopbackCookieScriptTests {
    private final class Pages: NSObject, WKURLSchemeHandler, WKUIDelegate {
        func webView(_ webView: WKWebView, start task: any WKURLSchemeTask) {
            let html = """
            <script>window.first = document.cookie; onmessage = (e) => { window.frame = e.data }</script>
            <iframe srcdoc="<script>parent.postMessage(String(prompt('\(LoopbackCookies.jarPrompt)')), '*')</script>"></iframe>
            """
            task.didReceive(URLResponse(url: task.request.url!, mimeType: "text/html", expectedContentLength: -1, textEncodingName: "utf-8"))
            task.didReceive(Data(html.utf8))
            task.didFinish()
        }

        func webView(_ webView: WKWebView, stop task: any WKURLSchemeTask) {}

        func webView(_ webView: WKWebView, runJavaScriptTextInputPanelWithPrompt prompt: String, defaultText: String?,
                     initiatedByFrame frame: WKFrameInfo) async -> String? {
            guard prompt == LoopbackCookies.jarPrompt,
                  LoopbackCookies.takesScriptCookie(mainFrame: frame.isMainFrame, originScheme: frame.securityOrigin.protocol),
                  let url = frame.request.url, let mac = URL(string: BrowserPanes.macPage(url))
            else { return nil }
            return await LoopbackCookies.jar(for: mac, store: webView.configuration.websiteDataStore)
        }
    }

    @Test func aPagesFirstScriptReadsTheStoresCookiesAsTheyAreThen() async throws {
        let pages = Pages()
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.setURLSchemeHandler(pages, forURLScheme: BrowserPanes.loopbackScheme)
        config.userContentController.addUserScript(LoopbackCookies.script)
        let view = WKWebView(frame: .zero, configuration: config)
        view.uiDelegate = pages
        let mac = try #require(URL(string: "http://localhost:4000/"))
        for (n, cookie) in ["a=1", "a=2"].enumerated() {
            await LoopbackCookies.keepCookies([cookie], for: mac, store: config.websiteDataStore)
            view.load(URLRequest(url: try #require(URL(string: "\(BrowserPanes.loopbackScheme)://localhost:4000/?\(n)"))))
            var seen: [String] = []
            for _ in 0..<200 where seen != [cookie, "null"] {
                try await Task.sleep(for: .milliseconds(50))
                let got = try? await view.evaluateJavaScript("location.search === '?\(n)' ? [window.first, window.frame] : []")
                seen = got as? [String] ?? []
            }
            #expect(seen == [cookie, "null"])
        }
    }
}
#endif
