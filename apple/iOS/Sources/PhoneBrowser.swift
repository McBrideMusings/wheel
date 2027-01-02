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
final class PhoneBrowser: NSObject, WKNavigationDelegate, WKUIDelegate, UIScrollViewDelegate {
    let pane: String
    /// The wheeld whose data store the web view was made with.
    @ObservationIgnored let server: String?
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
    /// Where the finger is on the page, for a watcher's pictures.
    @ObservationIgnored let touches = TouchWatch(target: nil, action: nil)
    /// The page's frames, for `eval_frame`.
    @ObservationIgnored private let frames = PageFrames()
    @ObservationIgnored private let handler: PageSchemeHandler
    /// The page `load` sent the web view to, until its navigation starts: one the browser started.
    @ObservationIgnored private var browserLoad: URL?
    /// Whether the latest main-frame navigation asked about was Back or Forward.
    @ObservationIgnored private var backForward = false
    /// A navigation that started and has not committed (`view.reload()` would load the page it is leaving), with
    /// the history entry when Back or Forward is on the way to one: going to it again keeps the pages ahead.
    @ObservationIgnored private var waiting: Waiting?
    private struct Waiting { let entry: WKBackForwardListItem? }
    /// The pane's home as the layout last named it: where `goHome` goes.
    private(set) var home: String
    @ObservationIgnored private var watches: [NSKeyValueObservation] = []
    @ObservationIgnored private var sound: PageSound?
    /// Whether the page makes sound now.
    private(set) var sounding = false
    /// Whether the web view has a page behind and ahead of this one.
    private(set) var canGoBack = false
    private(set) var canGoForward = false
    /// Whether the header is tucked into the small address label.
    private(set) var collapsed = false
    /// What the app's bars cover of the page's top, last handed over by `cover`.
    @ObservationIgnored private var bars = PageBars(covered: 0, tucked: 0, shown: 0)
    @ObservationIgnored private var barScroll = BarScroll()
    /// Why the last load failed, shown over the page until the next one starts.
    private(set) var failure: String?

    @ObservationIgnored private let daemon: PageDaemon

    init(pane: String, home: String, daemon: PageDaemon, console: @escaping (Bool, [ConsoleEntry]) -> Void) {
        self.pane = pane
        self.home = home
        self.daemon = daemon
        server = daemon.server
        let config = WKWebViewConfiguration()
        // The phone's own browser storage, shared by every browser pane of this wheeld it draws.
        config.websiteDataStore = daemon.siteStore
        // A video sent to the full-screen player as its pane comes on screen plays with no picture: let it play in the page.
        config.allowsInlineMediaPlayback = true
        let handler = PageSchemeHandler(pane: pane, daemon: daemon, loopback: true)
        self.handler = handler
        config.setURLSchemeHandler(handler, forURLScheme: BrowserPanes.loopbackScheme)
        view = WKWebView(frame: .zero, configuration: config)
        super.init()
        config.userContentController.add(CookieMessages(self), name: LoopbackCookies.cookieHandler)
        // The relay holds no reference to this browser, so the content controller, which retains
        // its handlers, keeps neither alive.
        config.userContentController.add(relay, name: BrowserConsole.handlerName)
        config.userContentController.add(FrameMessages(self), name: PageFrames.handlerName)
        // Every script is added here or by what follows, once, and none is ever removed.
        for script in [WKUserScript(source: BrowserConsole.script, injectionTime: .atDocumentStart, forMainFrameOnly: false),
                       WKUserScript(source: PageFrames.script, injectionTime: .atDocumentStart, forMainFrameOnly: false),
                       WKUserScript(source: Self.inlineVideoFile, injectionTime: .atDocumentStart, forMainFrameOnly: true),
                       LoopbackCookies.script] {
            config.userContentController.addUserScript(script)
        }
        // A script on the Mac's loopback is named by the page it stands for, as the Mac names it.
        relay.onMessage = { reset, entry in
            console(reset, entry.map { e in
                [ConsoleEntry(time: e.time, level: e.level, text: e.text,
                              url: e.url.map { URL(string: $0).map(BrowserPanes.macPage) ?? $0 }, line: e.line)]
            } ?? [])
        }
        handler.onCookies = { [weak self] in self?.cookiesChanged() }
        view.navigationDelegate = self
        view.uiDelegate = self
        view.scrollView.delegate = self
        // The scroll view's `contentInsetAdjustmentBehavior` stays WebKit's to set: that is how `insetPage` learns whether the
        // page asked to run under the home indicator.
        view.addGestureRecognizer(PageSwipeHold(page: view))
        view.addGestureRecognizer(touches)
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
        sound = PageSound(view) { [weak self] playing in
            guard let self, sounding != playing else { return }
            sounding = playing
            Log.info("sound: browser pane \(self.pane) \(playing ? "started" : "stopped")")
        }
        load(home)
    }

    /// The pane left the layout: nothing more comes from its page.
    func close() {
        sound = nil
        PageSchemeHandler.close(view)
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

    func scrollViewDidChangeAdjustedContentInset(_ scrollView: UIScrollView) {
        insetPage()
    }

    /// The app's bars cover the page's top as `bars` says now.
    func cover(_ bars: PageBars) {
        self.bars = bars
        insetPage()
    }

    /// Tells the page what is covered of it. The home indicator's strip is the web view's own safe area (`PageHost`): WebKit
    /// gives a page with `viewport-fit=cover` its height as `env(safe-area-inset-bottom)`, and for any other page adds it to
    /// the scroll view's inset, where it then counts as covered, so the page's fixed bars and its end stay above it.
    private func insetPage() {
        let scroll = view.scrollView
        let foot = max(0, scroll.adjustedContentInset.bottom - scroll.contentInset.bottom)
        // UIKit adds the status bar for a page that did not ask to run under it, and `bars` counts that already. Any share of
        // the covered top missing from the scroll inset, or over it, comes off `innerHeight` a second time.
        let top = bars.covered - (scroll.adjustedContentInset.top - scroll.contentInset.top)
        let inset = { (top: CGFloat) in UIEdgeInsets(top: top, left: 0, bottom: foot, right: 0) }
        guard view.obscuredContentInsets != inset(bars.covered) || scroll.contentInset.top != top else { return }
        let was = scroll.contentOffset.y
        let atTop = abs(was + scroll.adjustedContentInset.top) < 0.5
        view.setMinimumViewportInset(inset(bars.tucked), maximumViewportInset: inset(bars.shown))
        view.obscuredContentInsets = inset(bars.covered)
        scroll.contentInset.top = top
        // A page at its top stays there and a scrolled one keeps its place: UIKit leaves the first behind a taller header and
        // pulls a page scrolled a little to the top of a smaller one.
        let y = atTop ? -scroll.adjustedContentInset.top : was
        if scroll.contentOffset.y != y { scroll.contentOffset.y = y }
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

    /// `pane_reload`: load the page the browser is on again, one still on its way too.
    func reload() {
        if let entry = waiting?.entry {
            view.go(to: entry)
        } else if waiting == nil, let url = view.url, url == view.backForwardList.currentItem?.url {
            view.reload()
        } else {
            // A load that has not committed, or whose delegate has not heard it start yet, by its address.
            load(page)
        }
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
        if op == "eval_frame" { return await frames.eval(view, arg: arg ?? "", address: BrowserPanes.macPage) }
        return await BrowserInspect.run(op, arg: arg, in: view)
    }

    fileprivate func heard(_ message: WKScriptMessage) {
        frames.heard(message, from: view)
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
        guard let url = action.request.url else { return .allow }
        // Any other scheme is another app's: only a tapped link of an allowed one reaches it.
        let pageSchemes = ["http", "https", "file", "about", "data", "blob", BrowserPanes.loopbackScheme]
        if !pageSchemes.contains(url.scheme?.lowercased() ?? "") {
            if action.navigationType == .linkActivated, action.targetFrame?.isMainFrame != false, daemon.mayOpen(url) {
                await UIApplication.shared.open(url)
            }
            return .cancel
        }
        guard action.targetFrame?.isMainFrame != false else { return .allow }
        backForward = action.navigationType == .backForward
        // Who started a loopback navigation decides the `SameSite` of its cookies: the browser
        // (its own load, back, forward, reload) or the page in the frame that started it.
        if url.scheme == BrowserPanes.loopbackScheme {
            let byBrowser = url == browserLoad || [WKNavigationType.backForward, .reload].contains(action.navigationType)
            handler.navigation(to: url, from: byBrowser ? nil : action.sourceFrame.request.url)
        }
        if url == browserLoad { browserLoad = nil }
        return .allow
    }

    /// The cookie script's question (`LoopbackCookies.jarPrompt`), from the loopback page's top frame alone. A page's own
    /// `prompt` gets no answer.
    func webView(_ webView: WKWebView, runJavaScriptTextInputPanelWithPrompt prompt: String, defaultText: String?,
                 initiatedByFrame frame: WKFrameInfo) async -> String? {
        guard prompt == LoopbackCookies.jarPrompt,
              LoopbackCookies.takesScriptCookie(mainFrame: frame.isMainFrame, originScheme: frame.securityOrigin.protocol),
              let url = frame.request.url, let mac = URL(string: BrowserPanes.macPage(url))
        else { return nil }
        return await LoopbackCookies.jar(for: mac, store: webView.configuration.websiteDataStore)
    }

    /// A video file opened as the page plays in the pane: WebKit's own page for it leaves out the `playsinline` that asks for that.
    private static let inlineVideoFile = """
    if (document.contentType.startsWith('video/')) new MutationObserver(function (_, seen) {
      var video = document.querySelector('video');
      if (video) { video.playsInline = true; seen.disconnect(); }
    }).observe(document, { childList: true, subtree: true });
    """

    /// The store's cookies changed (a response set one, or the page wrote one): the page in view
    /// reads the store's.
    private func cookiesChanged() {
        guard let url = view.url, url.scheme == BrowserPanes.loopbackScheme, let mac = URL(string: BrowserPanes.macPage(url)) else { return }
        Task {
            let cookies = await LoopbackCookies.scriptCookies(for: mac, store: view.configuration.websiteDataStore)
            _ = try? await view.evaluateJavaScript(LoopbackCookies.refreshScript(cookies))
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
        // WebKit has made Back's or Forward's entry current already.
        waiting = Waiting(entry: backForward ? view.backForwardList.currentItem : nil)
    }

    func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
        waiting = nil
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
        waiting = nil
        let e = error as NSError
        // A navigation the page itself replaced (a link clicked mid-load) is no failure to show.
        if e.code == NSURLErrorCancelled { return }
        // WebKit ends a video file's load with 204, "Plug-in handled load": its own player took the page over.
        if e.domain == "WebKitErrorDomain", e.code == 204 {
            Log.info("browser pane \(pane) loaded")
            return
        }
        failure = WebPanes.describe(error)
        Log.info("browser pane \(pane) failed to load: \(failure ?? "")")
    }
}

/// How much of a page's top the app's bars cover: now, with the bars tucked, and with them out.
struct PageBars: Equatable {
    let covered: CGFloat
    let tucked: CGFloat
    let shown: CGFloat
}

/// Shows a phone browser pane's web view where SwiftUI puts it, told which parts of it the app's bars and the home
/// indicator cover.
struct PhoneBrowserBody: UIViewControllerRepresentable {
    let browser: PhoneBrowser
    let bars: PageBars
    /// How much of the web view's foot the home indicator covers.
    let foot: CGFloat

    func makeUIViewController(context: Context) -> PageHost { PageHost(browser.view) }

    func updateUIViewController(_ host: PageHost, context: Context) {
        host.foot = foot
        browser.cover(bars)
    }
}

/// Holds a web view and makes `foot` the bottom of its safe area. UIKit's own is none until the page is on screen, which
/// would move the page as it slides in.
final class PageHost: UIViewController {
    private let web: WKWebView
    var foot: CGFloat = 0 {
        didSet { if foot != oldValue { holdFoot() } }
    }

    init(_ web: WKWebView) {
        self.web = web
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    override func viewDidLoad() {
        super.viewDidLoad()
        web.frame = view.bounds
        web.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(web)
    }

    override func viewSafeAreaInsetsDidChange() {
        super.viewSafeAreaInsetsDidChange()
        holdFoot()
    }

    private func holdFoot() {
        let missing = max(0, foot - (view.safeAreaInsets.bottom - additionalSafeAreaInsets.bottom))
        if additionalSafeAreaInsets.bottom != missing { additionalSafeAreaInsets.bottom = missing }
    }
}

/// The buttons of a browser pane's panel.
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

/// A browser pane on the phone: the page fills its area under the pane's header. A scroll down, or a swipe up on the
/// header, tucks the header into a small label naming the site; a scroll up, a tap on the label or a new load bring it back.
struct BrowserPage<Header: View>: View {
    let model: PhoneModel
    let pane: String
    /// How much of the area's top the status bar covers.
    let top: CGFloat
    /// How much of its foot the home indicator covers.
    let foot: CGFloat
    /// Whether a field on the page has the keyboard.
    let pageTyping: Bool
    @ViewBuilder let header: () -> Header
    @State private var headerHeight: CGFloat = 0

    private var browser: PhoneBrowser? { model.browsers[pane] }

    var body: some View {
        if let browser {
            page(browser)
        } else {
            VStack(spacing: 0) {
                header()
                Color.clear
            }
            .padding(.top, top)
        }
    }

    private func page(_ browser: PhoneBrowser) -> some View {
        // WebKit raises when the least inset exceeds the most, so until the header is measured it counts as the label.
        let labelFoot = top + Racks.Browser.label + Racks.Browser.gap
        let shown = max(top + headerHeight, labelFoot)
        let collapsed = browser.collapsed
        // While a page field has the keyboard the header steps aside and only the status bar covers the page.
        let away = pageTyping
        let bars = away ? PageBars(covered: top, tucked: top, shown: top)
            : PageBars(covered: collapsed ? labelFoot : shown, tucked: labelFoot, shown: shown)
        return ZStack(alignment: .top) {
            BrowserContent(browser: browser, bars: bars, foot: foot)
            if away {
                EmptyView()
            } else if collapsed {
                if top > 0 {
                    LinearGradient(colors: [.black.opacity(Racks.Browser.fadeOpacity), .clear], startPoint: .top, endPoint: .bottom)
                        .frame(height: top + Racks.Browser.fade)
                        .allowsHitTesting(false)
                }
                label(browser).padding(.top, top)
            } else {
                header()
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { headerHeight = $0 }
                    .contentShape(Rectangle())
                    // A page that cannot scroll has no other way to put the header away.
                    .gesture(SwipeUp { browser.setCollapsed(true, by: "swipe") })
                    .padding(.top, top)
                    .background(Racks.Tone.bgPane.color)
                    .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
        .animation(.snappy(duration: 0.28), value: browser.collapsed)
        // The panel's field lies in a popover: its keyboard moves nothing behind it.
        .ignoresSafeArea(.keyboard, edges: browser.typing ? .bottom : [])
    }

    private func label(_ browser: PhoneBrowser) -> some View {
        Button { browser.setCollapsed(false, by: "tap") } label: {
            Text(browser.address.isEmpty ? "Browser" : browser.site)
                .font(.system(size: Racks.Browser.labelText, weight: .medium))
                .lineLimit(1)
                .foregroundStyle(Racks.Tone.textPrimary.color)
                .padding(.horizontal, Racks.Browser.side)
                .frame(height: Racks.Browser.label)
                .floating(Capsule())
        }
        .buttonStyle(.plain)
        // Dark for the app's own controls only: on the web view it would put every site in its dark theme.
        .environment(\.colorScheme, .dark)
        .accessibilityLabel("Show header")
        .accessibilityIdentifier("browser-show-header")
        .transition(.opacity)
    }
}

/// What a browser pane's ⋯ opens: the address, back, forward, reload and Home, the page in the phone's
/// own browser, and the bookmarks of the pane's `wheel.toml` files.
struct BrowserPanel: View {
    let model: PhoneModel
    let pane: String
    /// The pane's own items under the browser's, where the panel is the pane's menu.
    var items: (pane: String, kind: PaneKind, ask: PaneAsk)?
    var rename: (SpaceInfo) -> Void = { _ in }
    @Environment(\.dismiss) private var dismiss
    @State private var pending: (() -> Void)?
    @State private var height: CGFloat = 0
    @FocusState private var typing: Bool

    /// Bookmarks past this many scroll.
    private static let shownRows = 6

    var body: some View {
        // One scroll view as tall as its content where that fits: a second copy of the content would drop the
        // address field's keyboard when the keyboard shrinks the popover.
        ScrollView { content.onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 } }
        .scrollBounceBehavior(.basedOnSize)
        .frame(width: Racks.Browser.panel)
        .frame(idealHeight: height, maxHeight: height)
        .foregroundStyle(Racks.Tone.textPrimary.color)
        .environment(\.colorScheme, .dark)
        .onAppear {
            model.listBookmarks(forPane: pane)
            items?.ask.afterClosing = { show in
                pending = show
                dismiss()
            }
        }
        .onChange(of: typing) { _, now in model.browsers[pane]?.typing = now }
        .onDisappear {
            model.browsers[pane]?.typing = false
            items?.ask.afterClosing = nil
            pending?()
        }
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let browser = model.browsers[pane] {
                address(browser)
                HStack(spacing: 0) {
                    ForEach([BrowserButton.back, .forward, .reload, .home], id: \.self) { button($0, browser) }
                }
                if let url = URL(string: browser.address), url.scheme?.hasPrefix("http") == true {
                    Divider()
                    let target = model.externalPage(url)
                    row("safari", "Open in Default Browser", id: "browser-open-external",
                        reason: target == nil ? "Only Wheel can reach this machine" : nil) {
                        guard let target else { return }
                        Log.info("browser pane \(pane) opens \(target.host() ?? "?"):\(target.port ?? 0) in the default browser")
                        UIApplication.shared.open(target)
                        dismiss()
                    }
                }
                let marks = model.bookmarks[pane] ?? []
                if let failure = model.bookmarkFailures[pane] {
                    Divider()
                    Text("Bookmarks: \(failure)").font(.system(size: Racks.Browser.labelText))
                        .foregroundStyle(Racks.Tone.textSecondary.color)
                        .padding(.horizontal, Racks.Browser.side).padding(.vertical, Racks.Browser.gap)
                }
                if !marks.isEmpty {
                    Divider()
                    Text("Bookmarks")
                        .font(.system(size: Racks.Browser.labelText, weight: .semibold))
                        .foregroundStyle(Racks.Tone.textSecondary.color)
                        .padding(.horizontal, Racks.Browser.side).padding(.top, Racks.Browser.gap)
                    ScrollView {
                        VStack(spacing: 0) {
                            ForEach(Array(marks.enumerated()), id: \.offset) { index, mark in
                                row("bookmark", mark.title, id: "browser-bookmark-\(index)") {
                                    Log.info("browser pane \(pane) bookmark \(index) opened")
                                    // Read by wheeld as typed text, as the Mac reads it: `localhost:3000` is an address.
                                    model.browse(pane, mark.url)
                                    dismiss()
                                }
                            }
                        }
                    }
                    .frame(height: CGFloat(min(marks.count, Self.shownRows)) * Racks.Space.hitTarget)
                }
            }
            if let items {
                PaneItems(model: model, pane: items.pane, kind: items.kind, ask: items.ask)
                    .buttonStyle(PanelRow())
                    .labelStyle(PanelLabel())
                if let space = model.activeSpace {
                    Divider()
                    SpaceItems(model: model, space: space, rename: { rename(space) }, run: { items.ask.run($0) })
                        .buttonStyle(PanelRow())
                        .labelStyle(PanelLabel())
                        .disabled(!model.isConnected)
                }
            }
        }
        .padding(.vertical, Racks.Browser.gap)
    }

    private func address(_ browser: PhoneBrowser) -> some View {
        TextField("Search or enter address", text: Binding(get: { browser.urlText }, set: { browser.urlText = $0 }))
            .keyboardType(.URL)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .submitLabel(.go)
            .focused($typing)
            .onSubmit {
                model.submitURL(in: pane)
                dismiss()
            }
            .accessibilityIdentifier("browser-address")
            .font(.system(size: Racks.Browser.address))
            .padding(.horizontal, Racks.Browser.side)
            .frame(height: Racks.Space.hitTarget)
            .background(Racks.Tone.surfaceRaised.color, in: Capsule())
            .padding(.horizontal, Racks.Browser.gap)
    }

    private func button(_ which: BrowserButton, _ browser: PhoneBrowser) -> some View {
        Button {
            model.press(which, in: pane)
            // Back and forward are often pressed again; the others are done.
            if which == .reload || which == .home { dismiss() }
        } label: {
            Image(systemName: which.symbol).font(.system(size: Racks.Browser.icon, weight: .semibold))
                .frame(maxWidth: .infinity, minHeight: Racks.Space.hitTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .opacity(browser.enabled(which) ? 1 : 0.3)
        .disabled(!browser.enabled(which))
        .accessibilityLabel(which.label)
        .accessibilityIdentifier(which.accessibilityID)
    }

    /// A `reason` greys the row out and says under its title why it does nothing.
    private func row(_ symbol: String, _ title: String, id: String, reason: String? = nil,
                     action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: Racks.Browser.side) {
                Image(systemName: symbol).frame(width: Racks.Browser.icon + 4)
                VStack(alignment: .leading, spacing: 0) {
                    Text(title).lineLimit(1)
                    if let reason {
                        Text(reason).font(.system(size: Racks.Browser.labelText)).lineLimit(1)
                    }
                }
                Spacer(minLength: 0)
            }
            .font(.system(size: Racks.Browser.address))
            .padding(.horizontal, Racks.Browser.side)
            .frame(height: Racks.Space.hitTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(reason != nil)
        .opacity(reason == nil ? 1 : 0.4)
        .accessibilityIdentifier(id)
    }
}

/// A browser pane's ⋯: a tap opens the panel.
struct BrowserMenu: View {
    let model: PhoneModel
    let pane: String
    let kind: PaneKind
    /// The pane whose browser is drawn: a mirror's source.
    let source: String
    @State private var panelShown = false
    @State private var ask = PaneAsk()
    @State private var renaming: SpaceRename?

    var body: some View {
        Button { panelShown = true } label: { HeaderPillIcon(symbol: "ellipsis") }
            .buttonStyle(.plain)
            .accessibilityLabel("Pane menu")
            .popover(isPresented: $panelShown) {
                BrowserPanel(model: model, pane: source, items: (pane, kind, ask),
                             rename: { space in renaming = SpaceRename(server: model, space: space.id, name: space.name) })
                    .presentationCompactAdaptation(.popover).presentationBackground(Racks.Tone.bgPane.color)
            }
            .modifier(PaneDialogs(model: model, pane: pane, kind: kind, ask: ask))
            .modifier(SpaceDialogs(renaming: $renaming))
    }
}

/// An icon and title spaced as the panel's other rows are.
private struct PanelLabel: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: Racks.Browser.side) {
            configuration.icon.frame(width: Racks.Browser.icon + 4)
            configuration.title.lineLimit(1)
        }
    }
}

/// A pane item drawn as one of the panel's rows.
private struct PanelRow: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        // A row with a second line in a system menu (Folder's name) keeps it on the same row here.
        HStack(spacing: Racks.Browser.side) { configuration.label }
            .font(.system(size: Racks.Browser.address))
            .foregroundStyle(configuration.role == .destructive ? Color.red : Racks.Tone.textPrimary.color)
            .frame(maxWidth: .infinity, minHeight: Racks.Space.hitTarget, alignment: .leading)
            .padding(.horizontal, Racks.Browser.side)
            .contentShape(Rectangle())
            .opacity(!isEnabled ? 0.3 : configuration.isPressed ? 0.6 : 1)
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

/// The page under the header: the web view, and why it could not open when it could not.
private struct BrowserContent: View {
    let browser: PhoneBrowser
    let bars: PageBars
    let foot: CGFloat

    var body: some View {
        PhoneBrowserBody(browser: browser, bars: bars, foot: foot)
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

/// A swipe up that only ever starts upward. A SwiftUI `DragGesture` starts in any direction and takes
/// a sideways drag along the header from the pane pager.
private struct SwipeUp: UIGestureRecognizerRepresentable {
    let action: () -> Void

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
            guard let pan = gesture as? UIPanGestureRecognizer else { return false }
            let velocity = pan.velocity(in: nil)
            return -velocity.y > abs(velocity.x)
        }

        func gestureRecognizer(_ gesture: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool { true }
    }

    func makeCoordinator(converter: CoordinateSpaceConverter) -> Coordinator { Coordinator() }

    func makeUIGestureRecognizer(context: Context) -> UIPanGestureRecognizer {
        let pan = UIPanGestureRecognizer()
        pan.delegate = context.coordinator
        return pan
    }

    func handleUIGestureRecognizerAction(_ pan: UIPanGestureRecognizer, context: Context) {
        if pan.state == .ended { action() }
    }
}

private final class FrameMessages: NSObject, WKScriptMessageHandler {
    /// Weak: the content controller retains its handlers.
    weak var browser: PhoneBrowser?

    init(_ browser: PhoneBrowser) { self.browser = browser }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        browser?.heard(message)
    }
}

/// Hands `document.cookie` writes to the browser without the content controller, which retains
/// its handlers, keeping the browser alive.
private final class CookieMessages: NSObject, WKScriptMessageHandler {
    weak var browser: PhoneBrowser?
    init(_ browser: PhoneBrowser) { self.browser = browser }
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let line = message.body as? String,
              LoopbackCookies.takesScriptCookie(mainFrame: message.frameInfo.isMainFrame, originScheme: message.frameInfo.securityOrigin.protocol)
        else { return }
        MainActor.assumeIsolated { browser?.pageSetCookie(line) }
    }
}
