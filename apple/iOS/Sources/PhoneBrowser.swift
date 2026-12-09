import SwiftUI
import WebKit
import WheelKit
import WheelUI

/// One browser pane's page drawn by the phone itself (ADR-0005). The phone's web view is its own
/// browser: it opens at the pane's home once and then goes only where the person or an agent sends
/// it (a change of the home moves it nowhere), and nothing it does is reported to wheeld. A page on the Mac's loopback loads under
/// `BrowserPanes.loopbackScheme`, fetched from wheeld's `/loopback/<port>/`. Agents reach the
/// page with `--on phone`. What the page
/// writes to its console goes to wheeld as the phone's own (`wheel pane console --on phone`).
@MainActor
@Observable
final class PhoneBrowser: NSObject, WKNavigationDelegate, UIScrollViewDelegate {
    let pane: String
    @ObservationIgnored let view: WKWebView
    /// The page the web view is on, as the Mac names it.
    private(set) var page: String = "" {
        didSet { if !typing { urlText = address } }
    }
    /// What the URL bar holds: the page's address, or what the person is typing while `typing`.
    var urlText = ""
    /// Whether the URL bar has the keyboard. While it does, a page landing leaves `urlText` alone;
    /// when it lets go, the bar shows the page's address again.
    var typing = false {
        didSet { if !typing { urlText = address } }
    }
    @ObservationIgnored private let relay = ConsoleRelay()
    @ObservationIgnored private let handler: PageSchemeHandler
    /// The page `load` sent the web view to, until its navigation starts: one the browser started.
    @ObservationIgnored private var browserLoad: URL?
    /// The pane's home as the layout last named it: where `goHome` goes.
    private(set) var home: String
    /// Counts `prepareScripts` calls, so one that waited on the store while a later navigation
    /// started leaves the later one's scripts alone.
    @ObservationIgnored private var scriptGeneration = 0
    @ObservationIgnored private var watches: [NSKeyValueObservation] = []
    /// Keeps every drag that starts on the page for the page: the pane pager waits for it to fail.
    @ObservationIgnored private let pagerBlock = PagerBlock()
    /// Whether the web view has a page behind and ahead of this one.
    private(set) var canGoBack = false
    private(set) var canGoForward = false
    /// Whether the toolbar and the pane pill are tucked into the small address label.
    private(set) var collapsed = false
    /// What the app's bars cover of the web view, as last drawn; a check reads it.
    @ObservationIgnored var covered: UIEdgeInsets = .zero
    @ObservationIgnored private var barScroll = BarScroll()
    /// Why the last load failed, shown over the page until the next one starts.
    private(set) var failure: String?

    init(pane: String, home: String, daemon: PageDaemon, console: @escaping (Bool, [ConsoleEntry]) -> Void) {
        self.pane = pane
        self.home = home
        let config = WKWebViewConfiguration()
        // The phone's own browser storage, shared by every browser pane it draws.
        config.websiteDataStore = .default()
        let handler = PageSchemeHandler(pane: pane, daemon: daemon, loopback: true)
        self.handler = handler
        config.setURLSchemeHandler(handler, forURLScheme: BrowserPanes.loopbackScheme)
        view = WKWebView(frame: .zero, configuration: config)
        super.init()
        config.userContentController.add(CookieMessages(self), name: LoopbackCookies.cookieHandler)
        // The relay holds no reference to this browser, so the content controller, which retains
        // its handlers, keeps neither alive.
        config.userContentController.add(relay, name: BrowserConsole.handlerName)
        // A script on the Mac's loopback is named by the page it stands for, as the Mac names it.
        relay.onMessage = { reset, entry in
            console(reset, entry.map { e in
                [ConsoleEntry(time: e.time, level: e.level, text: e.text,
                              url: e.url.map { URL(string: $0).map(BrowserPanes.macPage) ?? $0 }, line: e.line)]
            } ?? [])
        }
        handler.onCookies = { [weak self] in self?.cookiesChanged() }
        view.navigationDelegate = self
        view.scrollView.delegate = self
        // The scroll view must start a page below the status bar, or WebKit reads it as scrolled and takes the bar's
        // height off `innerHeight` a second time.
        view.scrollView.contentInsetAdjustmentBehavior = .always
        view.addGestureRecognizer(pagerBlock)
        // A page that moves itself (history.pushState) changes the URL with no navigation.
        watches.append(view.observe(\.url, options: [.new]) { [weak self] web, _ in
            MainActor.assumeIsolated { self?.landed(web.url) }
        })
        watches.append(view.observe(\.canGoBack, options: [.new]) { [weak self] web, _ in
            MainActor.assumeIsolated { self?.canGoBack = web.canGoBack }
        })
        watches.append(view.observe(\.canGoForward, options: [.new]) { [weak self] web, _ in
            MainActor.assumeIsolated { self?.canGoForward = web.canGoForward }
        })
        load(home)
    }

    func setCollapsed(_ on: Bool, by why: String) {
        guard collapsed != on else { return }
        collapsed = on
        Log.info("browser pane \(pane) bars \(on ? "collapsed" : "shown") by \(why)")
    }

    func scrollViewWillBeginDragging(_ scrollView: UIScrollView) {
        beginScroll()
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        // Only a finger's scroll moves the bars, never the page's own.
        if scrollView.isDragging || scrollView.isDecelerating { scrolled() }
    }

    func beginScroll() {
        barScroll = BarScroll()
        scrolled()
    }

    func scrolled() {
        let scroll = view.scrollView
        let inset = scroll.adjustedContentInset
        let bottom = scroll.contentSize.height + inset.bottom - scroll.bounds.height
        if let hide = barScroll.moved(to: scroll.contentOffset.y, top: -inset.top, bottom: bottom) {
            setCollapsed(hide, by: "scroll")
        }
    }

    /// The layout holds `url` as this pane's home now. The browser stays where it is.
    func homeIs(_ url: String) {
        home = url
    }

    /// Go to the pane's home.
    func goHome() {
        load(home)
    }

    func goBack() { view.goBack() }
    func goForward() { view.goForward() }

    /// Go to `url`, which wheeld resolved from the URL bar or an agent's `pane page`.
    func open(_ url: String) {
        load(url)
    }

    /// `pane_reload`: load the page the browser is on again, or the last one it was sent to when none committed.
    func reload() {
        if view.url == nil { load(page) } else { view.reload() }
    }

    private func load(_ url: String) {
        page = url
        guard let target = BrowserPanes.phonePage(url) ?? URL(string: url) else {
            Log.info("browser pane \(pane) cannot load \(WebPanes.withoutQuery(URL(string: url) ?? URL(fileURLWithPath: "/")))")
            return
        }
        Log.info("browser pane \(pane) loading \(WebPanes.withoutQuery(target))")
        browserLoad = target
        view.load(URLRequest(url: target))
    }

    /// The web view is on `url` now: `page` names the page it stands for.
    private func landed(_ url: URL?) {
        guard let url, url.absoluteString != "about:blank" else { return }
        page = BrowserPanes.macPage(url)
    }

    /// `inspect_pane` `op` with `arg`, run on this page.
    func run(_ op: String, arg: String?) async -> BrowserInspect.Outcome {
        if op == "where" {
            let current = view.url.map(BrowserPanes.macPage) ?? (page.isEmpty ? "about:blank" : page)
            return .text(BrowserInspect.place(url: current.isEmpty ? "about:blank" : current, title: view.title ?? ""))
        }
        if op == "open" {
            guard let arg, !arg.isEmpty else { return .refused("open needs a page") }
            open(arg)
            return .text("")
        }
        return await BrowserInspect.run(op, arg: arg, in: view)
    }

    /// The page as a PNG, the part in view or with `full` the whole document, for `render_pane`.
    func shot(full: Bool) async -> Result<Data, BrowserInspect.Refusal> {
        return await BrowserInspect.shotPage(view, full: full).flatMap { image in
            BrowserInspect.png(image).map(Result.success) ?? .failure("the drawing could not be encoded as a PNG")
        }
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        // A page from elsewhere may link to the Mac's loopback page, but never post a form to it:
        // the request would reach the Mac's program with no Origin to refuse it by. A loopback
        // page may post to any loopback port, as on the Mac.
        if action.request.url?.scheme == BrowserPanes.loopbackScheme, (action.request.httpMethod ?? "GET") != "GET",
           action.sourceFrame.request.url.map({
               BrowserPanes.loopbackRequestAllowed(action.request.url!, document: $0, origin: nil, method: "GET")
           }) != true {
            Log.info("browser pane \(pane) refused a \(action.request.httpMethod ?? "-") to the Mac's loopback from another site")
            return .cancel
        }
        guard action.targetFrame?.isMainFrame != false, let url = action.request.url else { return .allow }
        // Who started a loopback navigation decides the `SameSite` of its cookies: the browser
        // (its own load, back, forward, reload) or the page in the frame that started it.
        if url.scheme == BrowserPanes.loopbackScheme {
            let byBrowser = url == browserLoad || [WKNavigationType.backForward, .reload].contains(action.navigationType)
            handler.navigation(to: url, from: byBrowser ? nil : action.sourceFrame.request.url)
        }
        if url == browserLoad { browserLoad = nil }
        await prepareScripts(for: url)
        return .allow
    }

    /// The user scripts the page about to load at `url` starts with: the console relay, and on
    /// the Mac's loopback a `document.cookie` from the store, which WebKit gives a custom scheme
    /// none of.
    /// This controller holds no other script: every one it runs is added here.
    private func prepareScripts(for url: URL) async {
        scriptGeneration += 1
        let generation = scriptGeneration
        var cookies: [(name: String, value: String)]?
        if url.scheme == BrowserPanes.loopbackScheme, let mac = URL(string: BrowserPanes.macPage(url)) {
            cookies = await LoopbackCookies.scriptCookies(for: mac, store: view.configuration.websiteDataStore)
        }
        guard generation == scriptGeneration else { return }
        let scripts = view.configuration.userContentController
        scripts.removeAllUserScripts()
        scripts.addUserScript(WKUserScript(source: BrowserConsole.script, injectionTime: .atDocumentStart, forMainFrameOnly: false))
        if let cookies { scripts.addUserScript(LoopbackCookies.cookieScript(cookies)) }
    }

    /// The store's cookies changed (a response set one, or the page wrote one): the page in view
    /// and the next one it loads read the store's.
    private func cookiesChanged() {
        guard let url = view.url, url.scheme == BrowserPanes.loopbackScheme, let mac = URL(string: BrowserPanes.macPage(url)) else { return }
        Task {
            let cookies = await LoopbackCookies.scriptCookies(for: mac, store: view.configuration.websiteDataStore)
            _ = try? await view.evaluateJavaScript(LoopbackCookies.refreshScript(cookies))
            await prepareScripts(for: url)
        }
    }

    /// The loopback page set `document.cookie = line`: keep it in the store, where the scheme
    /// handler's next request finds it.
    fileprivate func pageSetCookie(_ line: String) {
        guard let url = view.url, url.scheme == BrowserPanes.loopbackScheme, let mac = URL(string: BrowserPanes.macPage(url)) else { return }
        LoopbackCookies.queueScriptCookie(line, for: mac, store: view.configuration.websiteDataStore) { [weak self] in
            self?.cookiesChanged()
        }
    }

    func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
        failure = nil
        setCollapsed(false, by: "load")
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        Log.info("browser pane \(pane) loaded")
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        failed(error)
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        failed(error)
    }

    private func failed(_ error: Error) {
        // A navigation the page itself replaced (a link clicked mid-load) is no failure to show.
        if (error as NSError).code == NSURLErrorCancelled { return }
        failure = WebPanes.describe(error)
        Log.info("browser pane \(pane) failed to load: \(failure ?? "")")
    }
}

/// Shows a phone browser pane's web view where SwiftUI puts it, told which parts of it the app's bars cover.
struct PhoneBrowserBody: UIViewRepresentable {
    let browser: PhoneBrowser
    /// The covered insets now, with the bars tucked, and with them out.
    let covered: UIEdgeInsets
    let tucked: UIEdgeInsets
    let shown: UIEdgeInsets

    func makeUIView(context: Context) -> WKWebView { browser.view }

    func updateUIView(_ view: WKWebView, context: Context) {
        guard view.obscuredContentInsets != covered else { return }
        view.setMinimumViewportInset(tucked, maximumViewportInset: shown)
        view.obscuredContentInsets = covered
    }
}

/// What a browser pane's controls do: back and Home in the toolbar, forward and Reload in its ⋯.
enum BrowserButton: String, CaseIterable {
    case back, forward, home, reload

    var accessibilityID: String { "browser-\(rawValue)" }
    var label: String {
        switch self {
        case .back: "Back"
        case .forward: "Forward"
        case .home: "Home"
        case .reload: "Reload"
        }
    }
    var symbol: String {
        switch self {
        case .back: "chevron.backward"
        case .forward: "chevron.forward"
        case .home: "house"
        case .reload: "arrow.clockwise"
        }
    }
}

extension PhoneBrowser {
    /// What the URL bar shows while the person is not typing in it: the page's address, nothing on
    /// a blank page.
    var address: String { page == "about:blank" ? "" : page }

    /// The page's site, or its whole address when it names no host.
    var site: String { URL(string: address)?.host() ?? address }

    /// Whether `button` takes a press now: back and forward need a page to go to. A disabled
    /// button stays in its place, greyed.
    func enabled(_ button: BrowserButton) -> Bool {
        switch button {
        case .back: canGoBack
        case .forward: canGoForward
        case .home, .reload: true
        }
    }
}

/// A browser pane on the phone: the page fills its area, and a floating toolbar of back and Home, the URL bar and ⋯
/// lies over its foot. A scroll down, or a swipe down on the toolbar, tucks it into a small address label.
/// What the person types goes to wheeld (`browse`), which reads it as an address and sends only the
/// phone's browser there.
struct BrowserPage<More: View>: View {
    let model: PhoneModel
    let pane: String
    /// How much of the area's top the status bar covers, and how far above its foot the toolbar sits.
    let top: CGFloat
    let lift: CGFloat
    let keyboardUp: Bool
    @ViewBuilder let more: () -> More
    @FocusState private var typing: Bool

    private var browser: PhoneBrowser? { model.browsers[pane] }

    /// How far the toolbar sits above its foot: the home indicator's room is the keyboard's once it is up.
    private var rise: CGFloat { keyboardUp ? Racks.Browser.gap : lift }

    var body: some View {
        if let browser {
            page(browser)
        } else {
            Color.clear
        }
    }

    private func page(_ browser: PhoneBrowser) -> some View {
        // A keyboard a page field raised takes the toolbar's place; the URL bar's own carries it up.
        let away = keyboardUp && !browser.typing
        let tucked = UIEdgeInsets(top: top, left: 0, bottom: Racks.Browser.labelBottom + Racks.Browser.label + Racks.Browser.gap, right: 0)
        let shown = UIEdgeInsets(top: top, left: 0, bottom: rise + Racks.Browser.bar + Racks.Browser.gap, right: 0)
        let covered = away ? UIEdgeInsets(top: top, left: 0, bottom: 0, right: 0) : browser.collapsed ? tucked : shown
        return ZStack(alignment: .bottom) {
            BrowserContent(browser: browser, covered: covered, tucked: tucked, shown: shown)
            if top > 0 {
                LinearGradient(colors: [.black.opacity(Racks.Browser.fadeOpacity), .clear], startPoint: .top, endPoint: .bottom)
                    .frame(height: top + Racks.Browser.fade)
                    .frame(maxHeight: .infinity, alignment: .top)
                    .allowsHitTesting(false)
            }
            if !away {
                // Dark for the app's own controls only: on the web view it would put every site in its dark theme.
                Group {
                    if browser.collapsed {
                        label(browser)
                    } else {
                        toolbar(browser)
                    }
                }
                .environment(\.colorScheme, .dark)
            }
        }
        .animation(.snappy(duration: 0.28), value: browser.collapsed)
        .onChange(of: typing) { _, now in browser.typing = now }
        .onChange(of: covered, initial: true) { _, now in browser.covered = now }
    }

    private func toolbar(_ browser: PhoneBrowser) -> some View {
        HStack(spacing: Racks.Browser.gap) {
            HStack(spacing: 0) {
                button(.back, browser)
                button(.home, browser)
            }
            .padding(.horizontal, 4)
            .frame(height: Racks.Browser.bar)
            .floating(Capsule())
            address(browser)
            more()
        }
        .padding(.horizontal, Racks.Browser.side)
        .padding(.bottom, rise)
        .transition(.move(edge: .bottom).combined(with: .opacity))
        // Over the buttons, so a swipe that starts on one tucks the bar and presses nothing.
        .highPriorityGesture(DragGesture(minimumDistance: 20).onEnded { drag in
            if !browser.typing, drag.translation.height > abs(drag.translation.width) {
                browser.setCollapsed(true, by: "swipe")
            }
        })
    }

    private func button(_ which: BrowserButton, _ browser: PhoneBrowser) -> some View {
        Button { model.press(which, in: pane) } label: {
            Image(systemName: which.symbol).font(.system(size: Racks.Browser.icon, weight: .semibold))
                .frame(width: Racks.Browser.button, height: Racks.Space.hitTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(Racks.Tone.textPrimary.color.opacity(browser.enabled(which) ? 1 : 0.3))
        .disabled(!browser.enabled(which))
        .accessibilityLabel(which.label)
        .accessibilityIdentifier(which.accessibilityID)
    }

    private func address(_ browser: PhoneBrowser) -> some View {
        // At rest the bar names the site; while it has the keyboard it holds the whole address.
        let resting = !browser.typing && !browser.address.isEmpty
        return TextField("Search or enter address", text: Binding(get: { browser.urlText }, set: { browser.urlText = $0 }))
            .keyboardType(.URL)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .submitLabel(.go)
            .focused($typing)
            .onSubmit { model.submitURL(in: pane) }
            .accessibilityIdentifier("browser-address")
            // Clear, not hidden: a hidden field takes no tap.
            .foregroundStyle(resting ? Color.clear : Racks.Tone.textPrimary.color)
            .overlay {
                if resting {
                    Text(browser.site).lineLimit(1).foregroundStyle(Racks.Tone.textPrimary.color)
                        .allowsHitTesting(false).accessibilityHidden(true)
                }
            }
            .font(.system(size: Racks.Browser.address))
            .padding(.horizontal, Racks.Browser.side)
            .frame(maxWidth: .infinity)
            .frame(height: Racks.Browser.bar)
            .floating(Capsule())
    }

    private func label(_ browser: PhoneBrowser) -> some View {
        Button { browser.setCollapsed(false, by: "tap") } label: {
            Text(browser.address.isEmpty ? "Toolbar" : browser.site)
                .font(.system(size: Racks.Browser.labelText, weight: .medium))
                .lineLimit(1)
                .foregroundStyle(Racks.Tone.textPrimary.color)
                .padding(.horizontal, Racks.Browser.side)
                .frame(height: Racks.Browser.label)
                .floating(Capsule())
        }
        .buttonStyle(.plain)
        .padding(.bottom, Racks.Browser.labelBottom)
        .accessibilityLabel("Show toolbar")
        .accessibilityIdentifier("browser-show-toolbar")
        .transition(.opacity)
    }
}

extension View {
    /// A control floating over a web page.
    func floating(_ shape: some InsettableShape) -> some View {
        background(Racks.floatingControl, in: shape)
            .background(.ultraThinMaterial, in: shape)
            .overlay { shape.strokeBorder(Racks.Tone.surfaceRaised.color, lineWidth: 1) }
            .shadow(color: .black.opacity(Racks.Pill.shadowOpacity), radius: Racks.Pill.shadowRadius, y: Racks.Pill.shadowY)
    }
}

/// The page under the toolbar: the web view, and why it could not open when it could not.
private struct BrowserContent: View {
    let browser: PhoneBrowser
    let covered: UIEdgeInsets
    let tucked: UIEdgeInsets
    let shown: UIEdgeInsets

    var body: some View {
        PhoneBrowserBody(browser: browser, covered: covered, tucked: tucked, shown: shown)
            .overlay {
                if let failure = browser.failure {
                    ContentUnavailableView("Could not open the page", systemImage: "exclamationmark.triangle",
                                           description: Text(failure))
                        .background(.background)
                        .accessibilityIdentifier("browser-failure")
                }
            }
    }
}

/// A drag recogniser on the web view that every scroll view around it (the pane pager) must wait
/// to fail. It recognises any drag on the page and never fails one, so a sideways drag stays with
/// the page; it cancels no touches and runs beside the page's own gestures.
private final class PagerBlock: UIPanGestureRecognizer, UIGestureRecognizerDelegate {
    init() {
        super.init(target: nil, action: nil)
        cancelsTouchesInView = false
        delaysTouchesBegan = false
        delaysTouchesEnded = false
        delegate = self
    }

    func gestureRecognizer(_ gesture: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool {
        true
    }

    func gestureRecognizer(_ gesture: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer) -> Bool {
        guard let page = view, let scroller = other.view as? UIScrollView else { return false }
        // The web view's own scroll view is inside it; only one around it is the pager.
        return !scroller.isDescendant(of: page) && page.isDescendant(of: scroller)
    }
}

/// Hands `document.cookie` writes to the browser without the content controller, which retains
/// its handlers, keeping the browser alive.
private final class CookieMessages: NSObject, WKScriptMessageHandler {
    weak var browser: PhoneBrowser?
    init(_ browser: PhoneBrowser) { self.browser = browser }
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let line = message.body as? String else { return }
        MainActor.assumeIsolated { browser?.pageSetCookie(line) }
    }
}
