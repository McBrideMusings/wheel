import SwiftUI
import WebKit
import WheelKit
import WheelUI

/// One web pane's page. The model keeps it across swipes and layout changes, so a page keeps its
/// scroll position. The page opens under `WebPanes.scheme`; `PageSchemeHandler` fetches it from
/// the Mac's remote listener with the token in a header, pinning the listener's certificate.
@MainActor @Observable
final class WebPane: NSObject, WKNavigationDelegate {
    let pane: String
    let artifact: ArtifactRef
    /// Where the page opens under `/artifacts/<pane>/`; empty for an artifact.
    let path: String
    let view: WKWebView
    /// The data store the view was made with.
    let store: UUID
    @ObservationIgnored private var url: URL?
    @ObservationIgnored let load = PageLoad()
    @ObservationIgnored private var sound: PageSound?
    /// Whether the page makes sound now.
    private(set) var sounding = false
    private let daemon: PageDaemon

    init(pane: String, artifact: ArtifactRef, path: String = "", store: UUID, daemon: PageDaemon) {
        self.pane = pane
        self.daemon = daemon
        self.artifact = artifact
        self.path = path
        self.store = store
        let config = WKWebViewConfiguration()
        config.websiteDataStore = WKWebsiteDataStore(forIdentifier: store)
        // A page's video plays in the page, and its sound starts without a tap.
        config.allowsInlineMediaPlayback = true
        config.mediaTypesRequiringUserActionForPlayback = []
        let pages = PageSchemeHandler(pane: pane, daemon: daemon)
        config.setURLSchemeHandler(pages, forURLScheme: WebPanes.scheme)
        view = WKWebView(frame: .zero, configuration: config)
        super.init()
        view.navigationDelegate = self
        view.addGestureRecognizer(PageSwipeHold(page: view))
        pages.load = load
        sound = PageSound(view) { [weak self] playing in
            guard let self, sounding != playing else { return }
            sounding = playing
            Log.info("sound: web pane \(self.pane) \(playing ? "started" : "stopped")")
        }
    }

    /// The pane left the layout, or its card the screen: nothing more comes from its page.
    func close() {
        sound = nil
        PageSchemeHandler.close(view)
    }

    func load(_ url: URL) {
        self.url = url
        Log.info("web pane \(pane) loading \(WebPanes.withoutQuery(url))")
        view.load(URLRequest(url: url))
    }

    /// A file in the artifact's folder changed. Opens the address again rather than
    /// `WKWebView.reload()`, which does nothing when the first load never committed.
    func reload() {
        guard let url else { return }
        Log.info("web pane \(pane) reloading")
        view.load(URLRequest(url: url))
    }

    /// The page stays inside its pane's folder; a tapped link anywhere else opens in Safari.
    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        guard let target = action.request.url, let url else { return .cancel }
        if WebPanes.allowsInlineFrame(target, isMainFrame: action.targetFrame?.isMainFrame ?? true) { return .allow }
        let path = URLComponents(url: target, resolvingAgainstBaseURL: false)?.path ?? target.path
        if target.scheme == url.scheme, target.host == url.host, path.hasPrefix("/artifacts/\(pane)/") { return .allow }
        if action.navigationType == .linkActivated, daemon.mayOpen(target) {
            Log.info("web pane \(pane) opening \(WebPanes.withoutQuery(target)) in Safari")
            await UIApplication.shared.open(daemon.externalPage(target) ?? target)
        } else {
            Log.info("web pane \(pane) refused navigation to \(WebPanes.withoutQuery(target))")
        }
        return .cancel
    }

    func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) { load.started() }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        load.finished()
        let pane = pane
        let status = load.status.map(String.init) ?? "?"
        webView.evaluateJavaScript("document.body ? document.body.innerText : ''") { result, _ in
            let text = result as? String ?? ""
            Log.info("web pane \(pane) loaded, status \(status), \(text.count) characters of text")
        }
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        load.failed(error, in: webView)
        Log.info("web pane \(pane) failed to load: \(WebPanes.describe(error))")
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        load.failed(error, in: webView)
        Log.info("web pane \(pane) failed to load: \(WebPanes.describe(error))")
    }
}

/// Shows a web pane's view where SwiftUI puts it.
struct WebBody: UIViewRepresentable {
    let web: WebPane

    func makeUIView(context: Context) -> WKWebView { web.view }
    func updateUIView(_ view: WKWebView, context: Context) {}
}
