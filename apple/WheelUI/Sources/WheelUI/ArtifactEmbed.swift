import SwiftUI
import WebKit
import WheelKit
#if os(macOS)
import AppKit
#else
import UIKit
#endif

/// The artifacts plugin pages embed (`WebView{artifact}`, ADR-0047) on one client: each asks wheeld for its page with
/// `plugin_embed` and shows `/artifacts/<id>/` under the client's page scheme, exactly as a web pane's page. A host makes
/// one, hands it every wheeld message (`handle`, for the replies), calls `reload` when a page is to load again and `connected` on each new
/// connection, since a restarted wheeld knows none of the old page ids.
@MainActor
public final class ArtifactEmbeds {
    private let send: (ClientMsg) -> Void
    private let nextReq: () -> UInt64
    let daemon: PageDaemon
    private var waiting: [UInt64: ArtifactEmbed] = [:]
    private var live: [ObjectIdentifier: ArtifactEmbed] = [:]

    public init(daemon: PageDaemon, send: @escaping (ClientMsg) -> Void, nextReq: @escaping () -> UInt64) {
        self.daemon = daemon
        self.send = send
        self.nextReq = nextReq
    }

    /// The view of artifact `name` inside plugin pane `pane`'s page. `cwd` is the space's directory, which keys the page's
    /// browser storage as a web pane's is.
    public func view(pane: String, name: String, cwd: String) -> AnyView {
        AnyView(ArtifactEmbedView(embeds: self, pane: pane, name: name, cwd: cwd).id("\(pane)/\(name)"))
    }

    /// Ask again for every page shown: wheeld may have restarted and forgotten them.
    public func connected() {
        waiting = [:]
        for embed in live.values { open(embed) }
    }

    /// The pages shown that did not arrive whole.
    public var cutOff: Set<String> { Set(live.values.filter { $0.web != nil && !$0.load.whole }.compactMap(\.id)) }

    /// Load page `page` again in every embed showing it; false when none does.
    public func reload(page: String) -> Bool {
        let shown = live.values.filter { $0.id == page }
        shown.forEach { $0.reload() }
        return !shown.isEmpty
    }

    /// Take one wheeld message; true when it was for an embed.
    @discardableResult
    public func handle(_ msg: ServerMsg) -> Bool {
        switch msg {
        case let .pluginEmbed(req, _, _, scope, id):
            guard let embed = waiting.removeValue(forKey: req) else { return false }
            embed.show(id: id, scope: scope)
        case let .error(req?, _, message):
            guard let embed = waiting.removeValue(forKey: req) else { return false }
            embed.fail(message)
        default: return false
        }
        return true
    }

    /// What the debug state lists for plugin pane `pane`: each artifact it embeds, its page id, the HTTP status of its last
    /// document, its loads (reloads included) and wheeld's refusal.
    public func state(pane: String) -> [[String: Any]] {
        live.values.filter { $0.pane == pane }.map { e in
            var o: [String: Any] = ["artifact": e.name, "loads": e.loads]
            if let id = e.id { o["id"] = id }
            if let error = e.error { o["error"] = error }
            if let status = e.status { o["status"] = status }
            return o
        }
    }

    func appear(_ embed: ArtifactEmbed) {
        live[ObjectIdentifier(embed)] = embed
        open(embed)
    }

    func disappear(_ embed: ArtifactEmbed) {
        live[ObjectIdentifier(embed)] = nil
        waiting = waiting.filter { $0.value !== embed }
    }

    private func open(_ embed: ArtifactEmbed) {
        let req = nextReq()
        waiting[req] = embed
        send(.pluginEmbed(req: req, pane: embed.pane, artifact: embed.name))
    }
}

/// One embedded artifact: its page id once wheeld answered, and the web view showing it.
@MainActor @Observable
final class ArtifactEmbed: NSObject, WKNavigationDelegate {
    let pane: String
    let name: String
    let cwd: String
    private(set) var id: String?
    private(set) var error: String?
    private(set) var web: WKWebView?
    /// How tall the page's document said it is (`EmbedSize`), kept while the view is closed so it opens at that height.
    private(set) var contentHeight: Double?
    @ObservationIgnored private(set) var loads = 0
    @ObservationIgnored let load = PageLoad()
    var status: Int? { load.status }
    @ObservationIgnored private let daemon: PageDaemon

    init(pane: String, name: String, cwd: String, daemon: PageDaemon) {
        self.pane = pane
        self.name = name
        self.cwd = cwd
        self.daemon = daemon
    }

    /// The view is gone for good (SwiftUI released its state): its page's requests end with it. A view that
    /// disappears closes its page too (`onDisappear`) and asks for it again when it comes back.
    isolated deinit {
        close()
    }

    func show(id: String, scope: ArtifactScope) {
        error = nil
        let store = WebPanes.store(server: daemon.server, cwd: cwd, artifact: ArtifactRef(scope: scope, name: name))
        guard id != self.id || web?.configuration.websiteDataStore.identifier != store, let page = WebPanes.pageURL(pane: id) else { return }
        self.id = id
        close()
        let config = WKWebViewConfiguration()
        config.websiteDataStore = WKWebsiteDataStore(forIdentifier: store)
        let handler = PageSchemeHandler(pane: id, daemon: daemon)
        handler.load = load
        config.setURLSchemeHandler(handler, forURLScheme: WebPanes.scheme)
        config.userContentController.addUserScript(WKUserScript(source: EmbedSize.script, injectionTime: .atDocumentEnd, forMainFrameOnly: true))
        config.userContentController.add(SizeHandler(embed: self), name: EmbedSize.handlerName)
        let view = WKWebView(frame: .zero, configuration: config)
        view.navigationDelegate = self
        // See-through, so a page whose CSS sets no background shows what the pane draws under it.
        #if os(macOS)
        view.setValue(false, forKey: "drawsBackground")
        #else
        view.isOpaque = false
        view.backgroundColor = .clear
        view.scrollView.backgroundColor = .clear
        view.addGestureRecognizer(PageSwipeHold(page: view))
        #endif
        web = view
        loads += 1
        view.load(URLRequest(url: page))
    }

    func fail(_ message: String) {
        error = message
        close()
        id = nil
    }

    /// Drops the web view and ends its page's requests (`PageSchemeHandler.close`); the next `show` opens a new one.
    func close() {
        if let web {
            web.configuration.userContentController.removeScriptMessageHandler(forName: EmbedSize.handlerName)
            PageSchemeHandler.close(web)
        }
        web = nil
    }

    func measured(_ height: Double) {
        if contentHeight != height { contentHeight = height }
    }

    /// A file of the page changed. Opens the address again rather than `WKWebView.reload()`, which does nothing when the
    /// first load never committed.
    func reload() {
        guard let id, let page = WebPanes.pageURL(pane: id) else { return }
        loads += 1
        web?.load(URLRequest(url: page))
    }

    func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) { load.started() }
    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) { load.finished() }
    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) { load.failed(error, in: webView) }
    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) { load.failed(error, in: webView) }

    /// The page stays inside its own folder; a link anywhere else opens in the system's browser.
    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        guard let target = action.request.url, let id else { return .cancel }
        if WebPanes.allowsInlineFrame(target, isMainFrame: action.targetFrame?.isMainFrame ?? true) { return .allow }
        let path = URLComponents(url: target, resolvingAgainstBaseURL: false)?.path ?? target.path
        if target.scheme == WebPanes.scheme, path.hasPrefix("/artifacts/\(id)/") { return .allow }
        if action.navigationType == .linkActivated, daemon.mayOpen(target) {
            #if os(macOS)
            NSWorkspace.shared.open(target)
            #else
            await UIApplication.shared.open(daemon.externalPage(target) ?? target)
            #endif
        }
        return .cancel
    }
}

/// Hands the size script's messages to its embed without the web view's controller holding the embed.
private final class SizeHandler: NSObject, WKScriptMessageHandler {
    weak var embed: ArtifactEmbed?
    init(embed: ArtifactEmbed) { self.embed = embed }
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let height = (message.body as? NSNumber)?.doubleValue else { return }
        MainActor.assumeIsolated { embed?.measured(height) }
    }
}

/// The height an embedded artifact's document says it is, for a `WebView{height = "content"}` around it.
struct EmbedContentHeight: PreferenceKey {
    static let defaultValue: Double? = nil
    static func reduce(value: inout Double?, nextValue: () -> Double?) { value = nextValue() ?? value }
}

extension EnvironmentValues {
    /// Whether the embed is as tall as its page, so the page never scrolls inside it and a swipe scrolls the pane.
    @Entry var embedFitsContent = false
}

private struct ArtifactEmbedView: View {
    let embeds: ArtifactEmbeds
    @State private var embed: ArtifactEmbed
    @Environment(\.embedFitsContent) private var fits

    init(embeds: ArtifactEmbeds, pane: String, name: String, cwd: String) {
        self.embeds = embeds
        _embed = State(initialValue: ArtifactEmbed(pane: pane, name: name, cwd: cwd, daemon: embeds.daemon))
    }

    var body: some View {
        Group {
            if let web = embed.web {
                // A new page id makes a new web view, and SwiftUI shows the first one it made for as long as the identity is the same.
                ArtifactWebView(web: web, scrolls: !fits).id(ObjectIdentifier(web))
            } else {
                Text(embed.error ?? "Opening \(embed.name)")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                    .padding(8)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .preference(key: EmbedContentHeight.self, value: embed.contentHeight)
        .onAppear { embeds.appear(embed) }
        // A page scrolled out of a lazy list lets its web view go; it opens again, at the height it had, when it comes back.
        .onDisappear {
            embeds.disappear(embed)
            embed.close()
        }
    }
}

#if os(macOS)
private struct ArtifactWebView: NSViewRepresentable {
    let web: WKWebView
    let scrolls: Bool
    func makeNSView(context: Context) -> WKWebView { web }
    func updateNSView(_ view: WKWebView, context: Context) {}
}
#else
private struct ArtifactWebView: UIViewRepresentable {
    let web: WKWebView
    let scrolls: Bool
    func makeUIView(context: Context) -> WKWebView { web }
    func updateUIView(_ view: WKWebView, context: Context) { view.scrollView.isScrollEnabled = scrolls }
}
#endif
