import SwiftUI
import WebKit

/// What a page asks to show inside its own layout: a pane (ADR-0042, `Terminal{pane}` or `AgentChat{pane}`) or an artifact
/// (ADR-0047, `WebView{artifact}`).
public struct PaneEmbed: Hashable, Sendable {
    public enum Kind: String, Sendable { case terminal, agentChat = "agent_chat", artifact }
    public let kind: Kind
    /// The pane's id as wheeld names it (`p12`); for `artifact`, the artifact's name as `wheel artifact` takes it.
    public let pane: String
    public init(kind: Kind, pane: String) { self.kind = kind; self.pane = pane }
}

public extension EnvironmentValues {
    /// The hosting client's native view for an embedded pane. The host answers every pane of a kind it can show, with its own
    /// message for a pane that is gone; nil means this client cannot show that kind inside a page.
    @Entry var paneEmbed: (@MainActor (PaneEmbed) -> AnyView?)? = nil
    /// Where a `WebView{url}` keeps cookies and site data: the hosting client's store for the page's
    /// wheeld (`PageDaemon.siteStore`). A host that names none gets a store that keeps nothing.
    @Entry var paneWebStore: WKWebsiteDataStore? = nil
}

/// `Terminal{pane, height?}` and `AgentChat{pane, height?}`: the host's view of that pane, `height` points tall (default 320).
struct PaneEmbedView: View {
    let kind: PaneEmbed.Kind
    let node: ViewNode
    @Environment(\.paneEmbed) private var embed
    var body: some View {
        let p = node.props
        let pane = p["pane"]?.stringValue ?? ""
        let height = p["height"]?.numberValue ?? 320
        Group {
            if pane.isEmpty {
                PaneEmbedNote(text: "\(kind == .terminal ? "Terminal" : "AgentChat") names no pane")
            } else if let view = embed?(PaneEmbed(kind: kind, pane: pane)) {
                view
            } else {
                PaneEmbedNote(text: "This client cannot show \(kind == .terminal ? "a terminal" : "an agent chat") inside a page")
            }
        }
        .frame(maxWidth: .infinity)
        .frame(height: height)
        .clipShape(Rectangle())
        .accessibilityIdentifier("pane.\(kind.rawValue).\(pane)")
    }
}

/// `WebView{url, height?}`: WebKit's view of an http or https address, `height` points tall, or with no `height` the
/// height the rest of the pane leaves (as a height-less VideoStream, `ViewTree.fillsPane`). Links inside it navigate in
/// place and only to http or https; another `url` loads that address. An artifact's page with `height = "content"` is as
/// tall as its document says it is and never scrolls inside itself; any other `height` that is not a number is 320.
struct PaneWebViewView: View {
    let node: ViewNode
    @Environment(\.paneEmbed) private var embed
    @Environment(\.paneWebStore) private var webStore
    @State private var measured: Double?
    var body: some View {
        let p = node.props
        let raw = p["url"]?.stringValue ?? ""
        let artifact = p["artifact"]?.stringValue ?? ""
        let fits = !artifact.isEmpty && p["height"]?.stringValue == "content"
        let height: Double? = fits ? (measured ?? EmbedSize.unmeasured) : p["height"] == nil ? nil : (p["height"]?.numberValue ?? 320)
        Group {
            if !artifact.isEmpty && !raw.isEmpty {
                PaneEmbedNote(text: "WebView names both a url and an artifact")
            } else if !artifact.isEmpty {
                if let view = embed?(PaneEmbed(kind: .artifact, pane: artifact)) { view }
                else { PaneEmbedNote(text: "This client cannot show an artifact inside a page") }
            } else if let url = URL(string: raw), ["http", "https"].contains(url.scheme?.lowercased() ?? "") {
                let store = webStore ?? .nonPersistent()
                // A view keeps the store it was made with: another wheeld's is another view.
                EmbeddedWebView(url: url, store: store).id(store.identifier)
            } else {
                PaneEmbedNote(text: raw.isEmpty ? "WebView names no url" : "WebView shows only http and https addresses, not \(raw)")
            }
        }
        .environment(\.embedFitsContent, fits)
        .onPreferenceChange(EmbedContentHeight.self) { h in if fits, let h { measured = h } }
        .frame(maxWidth: .infinity, maxHeight: height == nil ? .infinity : nil)
        .frame(height: height.map { CGFloat($0) })
        .clipShape(Rectangle())
        .accessibilityIdentifier("pane.webview")
    }
}

/// Why an embed shows nothing, in the place it would have filled.
struct PaneEmbedNote: View {
    let text: String
    var body: some View {
        Text(text)
            .font(.system(size: 12))
            .foregroundStyle(.secondary)
            .multilineTextAlignment(.center)
            .padding(8)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.secondary.opacity(0.5), style: StrokeStyle(lineWidth: 1, dash: [3, 3])))
    }
}

/// One WKWebView, loading `url` when it first shows and whenever the page names another. Its navigation stays on http and
/// https: a link or redirect to any other scheme is cancelled, and a link that asks for a new window opens in place.
@MainActor
final class EmbeddedWebLoader: NSObject, WKNavigationDelegate, WKUIDelegate {
    var loaded: URL?
    func make(_ url: URL, store: WKWebsiteDataStore) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = store
        let web = WKWebView(frame: .zero, configuration: configuration)
        web.navigationDelegate = self
        web.uiDelegate = self
        load(url, in: web)
        return web
    }
    func load(_ url: URL, in web: WKWebView) {
        guard loaded != url else { return }
        loaded = url
        web.load(URLRequest(url: url))
    }
    static func allowed(_ url: URL?) -> Bool { ["http", "https", "about"].contains(url?.scheme?.lowercased() ?? "") }
    func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction) async -> WKNavigationActionPolicy {
        Self.allowed(navigationAction.request.url) ? .allow : .cancel
    }
    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration, for navigationAction: WKNavigationAction,
                 windowFeatures: WKWindowFeatures) -> WKWebView? {
        if Self.allowed(navigationAction.request.url) { webView.load(navigationAction.request) }
        return nil
    }
}

#if os(macOS)
struct EmbeddedWebView: NSViewRepresentable {
    let url: URL
    let store: WKWebsiteDataStore
    func makeCoordinator() -> EmbeddedWebLoader { EmbeddedWebLoader() }
    func makeNSView(context: Context) -> WKWebView { context.coordinator.make(url, store: store) }
    func updateNSView(_ web: WKWebView, context: Context) { context.coordinator.load(url, in: web) }
}
#else
struct EmbeddedWebView: UIViewRepresentable {
    let url: URL
    let store: WKWebsiteDataStore
    func makeCoordinator() -> EmbeddedWebLoader { EmbeddedWebLoader() }
    func makeUIView(context: Context) -> WKWebView {
        let web = context.coordinator.make(url, store: store)
        web.addGestureRecognizer(PageSwipeHold(page: web))
        return web
    }
    func updateUIView(_ web: WKWebView, context: Context) { context.coordinator.load(url, in: web) }
}
#endif
