import SwiftUI
import WebKit
import WheelKit
import WheelUI

/// A space's panes as swipeable pages, opened from home. Each page but a browser draws one header of its own (back to home,
/// its name over the space, ⋯); a browser page keeps those in its toolbar's ⋯. Nothing sits above either.
struct SpaceCarousel: View {
    let model: PhoneModel
    let servers: ServerList
    @State private var page: String?
    /// The backgrounded pane the last page shows in place; none shows the list.
    @State private var openTray: String?
    /// The panes list, in place of the page: the space's panes, then its agents. A page header's title opens it.
    @State private var panesOpen = false
    /// The plugin view drawn over the whole window (ADR-0064), by address; none shows the space.
    @State private var viewShown: String?
    /// The session overview, over the pages.
    @State private var overviewOpen = false
    /// The gear's Settings while it is open, a new sheet each time, so its opening page is its own.
    @State private var settingsShown: SettingsOpening?
    /// The on-screen keyboard is up: the pane pill hides (HANDOFF.md §4.1).
    @State private var keyboardUp = false
    /// The pane on screen, set once a page change has closed the last page's keyboard: its picker may take it.
    @State private var keysPane: String?

    /// The plugin views the open space offers.
    private var spaceViews: [ViewInfo] { model.activeSpace.flatMap { model.views[$0.id] } ?? [] }

    var body: some View {
        GeometryReader { geo in
            let landscape = geo.size.width > geo.size.height
            let pages = self.pages
            let panes = pages.panes
            let spacesMode = showsPages
            // While a browser page is on screen the pages run from the screen's top to its foot; any other page is laid
            // out inside the safe area. A pinned pane's sheet ends the pages above it instead.
            let browser = shownBrowser(pages: pages)
            let bleed = browser != nil && model.activeSpace.flatMap { model.sheet(in: $0.id) } == nil
            // A browser page has no pane pill, so its toolbar is the only bottom bar, as in Safari. Its neighbours in the
            // pager still keep room for the pill.
            let pillShown = showsPill(pages: pages) && browser == nil
            let frame = PageFrame(bleed: bleed, top: geo.safeAreaInsets.top, bottom: KeyboardWatch.homeInset,
                                  pill: showsPill(pages: pages))
            let tucked = browser?.collapsed == true
            VStack(spacing: 0) {
                // The sheet lies over the pages, so moving it moves none. Its header never leaves the screen, so while a
                // pane is pinned the pages end above it and it covers no control.
                ZStack(alignment: .bottom) {
                    VStack(spacing: 0) {
                        if panesOpen {
                            PageHeader(title: "Panes", subtitle: model.activeSpace?.name ?? "", back: {
                                Log.info("panes list: back")
                                panesOpen = false
                            })
                            ViewStrip(views: spaceViews, shown: nil) { viewShown = $0.address }
                            PanesList(model: model, panes: panes, shown: shownPane(pages: pages)) { id in
                                Log.info("panes list: open \(id)")
                                panesOpen = false
                                if let space = model.activeSpace { model.focus(space: space.id, pane: id) }
                            } done: {
                                panesOpen = false
                            }
                        } else if panes.isEmpty && pages.tray.isEmpty {
                            PageHeader(title: model.activeSpace?.name ?? "No space", subtitle: model.serverName, back: goHome)
                            ContentUnavailableView(pinnedIDs.isEmpty ? connectionText : "Every pane is pinned", systemImage: "rectangle.on.rectangle")
                                .accessibilityIdentifier("no panes")
                                .frame(maxHeight: .infinity)
                        } else {
                            TabView(selection: $page) {
                                ForEach(panes, id: \.id) { pane in
                                    paneView(pane, frame)
                                        // Each page of the pager keeps its own safe area, so each gives it up.
                                        .ignoresSafeArea(.container, edges: bleed ? .vertical : [])
                                        .tag(Optional(pane.id))
                                }
                                if !pages.tray.isEmpty {
                                    BackgroundedPage(model: model, tray: pages.tray, open: $openTray, back: goHome) { paneView($0, frame) }
                                        // The backgrounded panes' list is a page like any other; a pane open in it frames itself.
                                        .padding(.top, openTray == nil ? frame.keptTop : 0)
                                        .padding(.bottom, openTray == nil ? frame.keptBottom : 0)
                                        .ignoresSafeArea(.container, edges: bleed ? .vertical : [])
                                        .tag(Optional(Pages.trayID))
                                }
                            }
                            .tabViewStyle(.page(indexDisplayMode: .never))
                            .ignoresSafeArea(.container, edges: bleed ? .vertical : [])
                            .background { pagesProbe(pages: pages) }
                        }
                    }
                    // Voice mode shrunk floats over whichever pane is showing.
                    .overlay(alignment: .top) {
                        if model.voice.stage != .off, model.voice.layout == .pill { VoicePill(model: model).padding(.top, 6 + frame.keptTop) }
                    }
                    // Over the pages, so it pushes nothing when it comes or goes.
                    .overlay(alignment: .top) {
                        if case .unreachable = model.connection, !panes.isEmpty || !pages.tray.isEmpty {
                            // Below the page's header: it stays as long as the server is gone, and back and the title stay in reach.
                            UnreachableNotice(server: model.serverName).padding(.horizontal, 12)
                                .padding(.top, Racks.Chat.headerControl + 2 * Racks.Space.gap + 6 + frame.keptTop)
                        } else if model.showsServerBehind {
                            ServerBehindNotice(model: model).padding(.horizontal, 12).padding(.top, 6 + frame.keptTop)
                        }
                    }
                    .padding(.bottom, !panesOpen && spacesMode && model.activeSpace.flatMap { model.sheet(in: $0.id) } != nil ? PinSheetView<EmptyView>.headerHeight : 0)
                    if !panesOpen, spacesMode, let space = model.activeSpace, let sheet = model.sheet(in: space.id),
                       let pane = space.allPanes.first(where: { $0.id == sheet.pane }) {
                        PinSheetView(model: model, space: space, sheet: sheet, pane: pane) { kindView($0, page: false) }
                    }
                }
                // The pill's place under the pages; the pill itself is the overlay below.
                if pillShown, !bleed {
                    Color.clear.frame(height: Racks.Pill.top + Racks.Pill.height + Racks.Pill.bottom)
                }
            }
            // The pill sits a fixed distance from the screen's bottom edge, whatever the safe area says, and never
            // rides up with a rising keyboard in the moment before the keyboard's notice hides it.
            .ignoresSafeArea(.container, edges: bleed ? .vertical : (pillShown ? .bottom : []))
            .overlay(alignment: .bottom) {
                if pillShown {
                    pill(pages: pages)
                        .opacity(tucked ? 0 : 1)
                        .allowsHitTesting(!tucked)
                        .accessibilityHidden(tucked)
                        .animation(.snappy(duration: 0.28), value: tucked)
                        .padding(.bottom, Racks.Pill.bottom)
                        .frame(maxHeight: .infinity, alignment: .bottom)
                        .ignoresSafeArea([.container, .keyboard], edges: .bottom)
                }
            }
            .overlay {
                if let view = spaceViews.first(where: { $0.address == viewShown }), let space = model.activeSpace {
                    ViewWindow(model: model, space: space.id, views: spaceViews, shown: view,
                               open: { viewShown = $0.address }, close: { viewShown = nil })
                        .background(Racks.Tone.bgPane.color.ignoresSafeArea())
                }
            }
            .overlay {
                if overviewOpen {
                    SessionOverview(model: model, servers: servers, openSettings: { settingsShown = SettingsOpening(route: nil) }) {
                        overviewOpen = false
                    }
                }
            }
            .onChange(of: trayIDs) { _, ids in trayChanged(ids) }
            .onChange(of: pinnedIDs) { old, new in pinsChanged(from: old, to: new) }
            .onChange(of: shownPageName(pages: pages), initial: true) { _, name in Log.info("page name: \(name ?? "none")") }
            .onChange(of: panesOpen) { _, open in Log.info("panes list \(open ? "open" : "closed"): \(panes.count) panes") }
            .modifier(KeyboardWatch(up: $keyboardUp))
            .onChange(of: panesOpen || overviewOpen ? nil : shownPane(pages: pages), initial: true) { _, shown in
                // After this update's other changes, the page change's closing of the keyboard among them.
                Task { @MainActor in keysPane = shown }
            }
        }
        .onChange(of: model.activeSpace?.id) { _, _ in panesOpen = false }
        .onChange(of: model.activeSpace?.focus, initial: true) { _, focus in follow(focus) }
        .onChange(of: model.activeSpace?.id) { _, _ in follow(model.activeSpace?.focus) }
        .onChange(of: page, initial: true) { _, new in model.show(pane: new == Pages.trayID ? openTray : new) }
        .onChange(of: openTray) { _, open in
            guard page == Pages.trayID else { return }
            model.show(pane: open)
            // A tap on a row, as a swipe does: tell the daemon what the phone shows.
            if let space = model.activeSpace, let open, open != space.focus { model.focus(space: space.id, pane: open) }
        }
        .onChange(of: page) { _, new in
            // A page left behind comes back with its bars out.
            for browser in model.browsers.values { browser.setCollapsed(false, by: "page") }
            // Another page closes the keyboard; only an empty pane's picker takes it again without a tap.
            let closed = UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
            Log.info("page \(new ?? "none"): keyboard \(closed ? "closed" : "was not up")")
            // A swipe: tell the daemon, so the Mac's focus follows.
            if let space = model.activeSpace, let new, new != Pages.trayID, new != space.focus { model.focus(space: space.id, pane: new) }
        }
        .task { await driveFromEnvironment() }
        .sheet(item: $settingsShown) { opening in
            SettingsView(servers: servers, opening: opening.route)
        }
        .alert("Could not change the pane", isPresented: Binding(get: { model.menuError != nil }, set: { if !$0 { model.menuError = nil } })) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(model.menuError ?? "")
        }
        .alert("Could not change the space", isPresented: Binding(get: { model.spaceError != nil }, set: { if !$0 { model.spaceError = nil } })) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(model.spaceError ?? "")
        }
    }

    /// The daemon moved focus (the Mac, the CLI, or a tile in the agent sheet), or the phone changed
    /// space: the page follows. A backgrounded pane is on the last page, open in place.
    private func follow(_ focus: String?) {
        guard let focus else { return }
        if pinnedIDs.contains(focus) {
            // A pinned pane is the sheet's, never a page: the sheet shows it and the page stays.
            model.showPinned(focus)
        } else if model.activeSpace?.site(of: focus) == .backgrounded {
            if openTray != focus { openTray = focus }
            if page != Pages.trayID { page = Pages.trayID }
        } else if page != focus {
            page = focus
        }
    }

    private func goHome() {
        Log.info("page header: back to home")
        servers.goHome()
    }

    /// Back from `pane`: a backgrounded pane open in place goes back to the backgrounded list, any other page home.
    private func back(from pane: String) -> () -> Void {
        if page == Pages.trayID, openTray == pane {
            return {
                Log.info("page header: back to the backgrounded panes")
                openTray = nil
            }
        }
        return goHome
    }

    /// A page: a browser fills it under its own toolbar; an agent chat draws its own header; any other pane gets the page
    /// header over it (a mirror's names what it shows).
    @ViewBuilder private func paneView(_ pane: (id: String, kind: PaneKind), _ frame: PageFrame) -> some View {
        if isBrowser(pane) {
            BrowserPage(model: model, pane: model.mirror(pane.id)?.source ?? pane.id, top: frame.bleed ? frame.top : 0,
                        lift: frame.browserLift,
                        keyboardUp: keyboardUp) {
                PaneMenu(model: model, pane: pane.id, kind: pane.kind, openSettings: { settingsShown = SettingsOpening(route: nil) }) {
                    browserItems(model.mirror(pane.id)?.source ?? pane.id)
                    Divider()
                    Button("Panes", systemImage: "rectangle.on.rectangle", action: openPanes)
                    Button("Overview", systemImage: "square.grid.2x2", action: openOverview)
                    Button(openTray == pane.id && page == Pages.trayID ? "Back to Backgrounded" : "Back to Spaces",
                           systemImage: "chevron.backward", action: back(from: pane.id))
                    Divider()
                } label: {
                    BrowserMore()
                }
            }
        } else if case .agent = pane.kind, model.mirror(pane.id) == nil {
            kindView(pane)
                .padding(.top, frame.keptTop)
                .padding(.bottom, frame.keptBottom)
        } else {
            VStack(spacing: 0) {
                PageHeader(title: model.activeSpace.map { model.pageName(pane.id, in: $0) } ?? pane.id,
                           subtitle: model.activeSpace?.name ?? "",
                           kind: pane.kind,
                           back: back(from: pane.id),
                           switcher: openPanes) {
                    HeaderPill(overview: openOverview) {
                        PaneMenu(model: model, pane: pane.id, kind: pane.kind, openSettings: { settingsShown = SettingsOpening(route: nil) }) {
                            EmptyView()
                        } label: {
                            HeaderPillIcon(symbol: "ellipsis")
                        }
                    }
                }
                kindView(pane)
            }
            .padding(.top, frame.keptTop)
            .padding(.bottom, frame.keptBottom)
        }
    }

    private func isBrowser(_ pane: (id: String, kind: PaneKind)) -> Bool {
        if case .browser = pane.kind { return model.pluginPanes[pane.id] == nil && model.webPanes[pane.id] == nil }
        return false
    }

    /// The browser the page on screen draws, if it draws one.
    private func shownBrowser(pages: Pages) -> PhoneBrowser? {
        guard !panesOpen, let id = shownPane(pages: pages),
              let pane = (pages.panes + pages.tray).first(where: { $0.id == id }), isBrowser(pane) else { return nil }
        return model.browsers[model.mirror(id)?.source ?? id]
    }

    @ViewBuilder private func browserItems(_ pane: String) -> some View {
        Button("Forward", systemImage: BrowserButton.forward.symbol) { model.press(.forward, in: pane) }
            .disabled(model.browsers[pane]?.enabled(.forward) != true)
            .accessibilityIdentifier(BrowserButton.forward.accessibilityID)
        Button("Reload", systemImage: BrowserButton.reload.symbol) { model.press(.reload, in: pane) }
            .accessibilityIdentifier(BrowserButton.reload.accessibilityID)
        if let url = model.browsers[pane].flatMap({ URL(string: $0.address) }), url.scheme?.hasPrefix("http") == true {
            Button("Open in Default Browser", systemImage: "safari") { UIApplication.shared.open(url) }
                .accessibilityIdentifier("browser-open-external")
        }
    }

    private func openOverview() {
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        overviewOpen = true
    }

    private func openPanes() {
        Log.info("page header: panes")
        panesOpen = true
    }

    /// The page a pane of this kind draws. In the pin sheet (`page` false) an agent leaves out the page's ⋯: the sheet's header holds the pinned pane's menu.
    @ViewBuilder private func kindView(_ pane: (id: String, kind: PaneKind), page: Bool = true) -> some View {
        if case let .terminal(term, _) = pane.kind, model.mirror(pane.id) != nil {
            // A mirror can sit in its source's space, beside the source's page, so it draws a surface of its own.
            TerminalEmbed(model: model, host: pane.id, term: term).id(term)
                .overlay(SwipeArea.tint.allowsHitTesting(false))
        } else if case let .terminal(term, _) = pane.kind {
            TerminalPageSurface(model: model, term: term)
                // The surface draws its own opaque background, so the tint goes over it.
                .overlay(SwipeArea.tint.allowsHitTesting(false))
        } else if case let .agent(agent, harness, _) = pane.kind, let chat = model.chats[agent] {
            AgentPane(model: model, pane: pane.id, agent: agent, harness: harness, chat: chat,
                      back: back(from: pane.id), switcher: openPanes, settings: page ? { settingsShown = SettingsOpening(route: nil) } : nil,
                      overview: page ? { openOverview() } : nil)
                // Behind the page, so what scrolls sideways on its own fill (a code block) stays untinted.
                .background(SwipeArea.tint)
        } else if let link = model.pluginPanes[pane.id] {
            PluginPage(model: model, pane: link.pane, plugin: link.plugin)
        } else if let web = model.webPanes[pane.id] {
            WebBody(web: web)
        } else if let files = model.filesPanes[model.mirror(pane.id)?.source ?? pane.id] {
            FilesPage(files: files, look: model.appearance(forPane: pane.id))
        } else if case .empty = pane.kind {
            PanePickerView(model: model, pane: pane.id, shown: page && keysPane == pane.id).id(pane.id)
        } else if case .browser = pane.kind {
            // Only the pin sheet draws a browser through here, and its header holds the pane's menu.
            // A mirror draws its source's browser: wheeld knows only the source as a browser pane.
            let source = model.mirror(pane.id)?.source ?? pane.id
            BrowserPage(model: model, pane: source, top: 0, lift: Racks.Browser.gap, keyboardUp: keyboardUp) {
                Menu { browserItems(source) } label: { BrowserMore() }
                    .accessibilityLabel("Browser menu")
            }
        } else {
            PanePlaceholder(id: pane.id, kind: pane.kind)
        }
    }

    private var connectionText: String {
        switch model.connection {
        case .connecting: "Connecting…"
        case .connected: model.activeSpace == nil ? "No spaces in \(model.shownSession?.name ?? "this session")" : "No panes"
        case let .unreachable(why): "Cannot reach the Mac: \(why)"
        }
    }

    /// The shown space's pages.
    private var pages: Pages { Pages(model.activeSpace, pinned: pinnedIDs) }

    private var trayIDs: [String] { pages.tray.map(\.id) }

    /// The shown page's name: the context line's pane. Nil on the backgrounded panes' list and with no page.
    private func shownPageName(pages: Pages) -> String? {
        let ids = pages.pageIDs
        guard let space = model.activeSpace, let shown = ids.contains(page ?? "") ? page : ids.first else { return nil }
        if shown == Pages.trayID { return openTray.map { model.pageName($0, in: space) } }
        return model.pageName(shown, in: space)
    }

    /// The shown space's pinned panes, drawn in the sheet and left out of the pages.
    private var pinnedIDs: [String] { model.activeSpace.map { model.pins.pinned(in: $0.id) } ?? [] }

    /// The page on screen was pinned: its neighbour takes its place, the next page else the one before, the backgrounded
    /// panes' page included. With no page on screen (every pane was pinned), the first page there is now.
    private func pinsChanged(from old: [String], to new: [String]) {
        let now = Pages(model.activeSpace, pinned: new).pageIDs
        guard page == nil || !now.contains(page ?? "") else { return }
        let was = Pages(model.activeSpace, pinned: old).pageIDs
        guard let page, let i = was.firstIndex(of: page) else {
            self.page = now.first
            return
        }
        self.page = (was[(i + 1)...] + was[..<i].reversed()).first(where: now.contains) ?? now.first
    }

    /// The pane open in place left the tray, or the tray emptied: back to the list, or to the grid.
    private func trayChanged(_ ids: [String]) {
        if let open = openTray, !ids.contains(open) { openTray = nil }
        if ids.isEmpty, page == Pages.trayID { page = model.activeSpace?.focus }
    }

    /// Whether the body shows a space's pages.
    private var showsPages: Bool { model.activeSpace != nil }

    /// The page on screen: the pane open in place on the backgrounded panes' page, else the page's pane.
    private func shownPane(pages: Pages) -> String? {
        let shown = pages.pageIDs.contains(page ?? "") ? page : pages.pageIDs.first
        return shown == Pages.trayID ? openTray : shown
    }

    private func trayNeedsYou(_ tray: [(id: String, kind: PaneKind)]) -> Bool {
        tray.contains { if case .needsYou = model.paneStatus($0.id) { true } else { false } }
    }

    /// The pages' positions for a check, and VoiceOver's swipe up and down through them.
    private func pagesProbe(pages: Pages) -> some View {
        let ids = pages.pageIDs
        let index = pages.index(of: page)
        let step = { (delta: Int) in
            let target = index + delta
            Log.info("pages: step \(delta > 0 ? "right" : "left"), page \(ids.indices.contains(target) ? ids[target] : "none")")
            if ids.indices.contains(target) { go(ids[target]) }
        }
        return Color.clear
            .accessibilityElement()
            .accessibilityLabel("Pages")
            .accessibilityValue(pages.positions(current: index, trayNeedsYou: trayNeedsYou(pages.tray)))
            .accessibilityIdentifier("pages")
            .accessibilityAdjustableAction { direction in
                switch direction {
                case .increment: step(1)
                case .decrement: step(-1)
                @unknown default: break
                }
            }
    }

    private func go(_ id: String) { withAnimation { page = id } }

    /// The pill shows over a space's pages, never over the panes list or while the keyboard is up.
    private func showsPill(pages: Pages) -> Bool {
        showsPages && !panesOpen && !keyboardUp && !pages.pageIDs.isEmpty
    }

    /// The pane pill: one item per page, the tray's
    /// page last, and a + whose menu makes a pane beside the shown one.
    private func pill(pages: Pages) -> some View {
        let space = model.activeSpace
        let needs = { (id: String) in if case .needsYou = model.paneStatus(id) { true } else { false } }
        var items = pages.panes.map { pane in
            PillItem(id: pane.id,
                     glyph: .pane(PaneTile(pane.kind)),
                     label: space.map { model.pageName(pane.id, in: $0) } ?? pane.id,
                     needsYou: needs(pane.id))
        }
        if !pages.tray.isEmpty {
            items.append(PillItem(id: Pages.trayID, glyph: .symbol("tray"), label: "Backgrounded panes", needsYou: trayNeedsYou(pages.tray)))
        }
        let shown = pages.pageIDs.contains(page ?? "") ? page : pages.pageIDs.first
        return PanePill(items: items, selected: shown, canAdd: model.isConnected) { id in
            Log.info("pane pill: tap \(id)")
            // Set without an animation: an animated jump in the paged TabView can come to rest a page past the target.
            page = id
        } menu: {
            ForEach(AgentInfo.pickable(model.agents), id: \.name) { agent in
                Button { newPane(.agent(agent.name)) } label: { PaneTile.agent(agent.name).label(agent.name.capitalized) }
            }
            Button { newPane(.terminal) } label: { PaneTile.terminal.label("Terminal") }
                .accessibilityIdentifier("new pane terminal")
            Button { newPane(.browser) } label: { PaneTile.browser.label("Browser") }
                .accessibilityIdentifier("new pane browser")
            Button { newPane(.empty) } label: { PaneTile(.empty).label("Empty") }
                .accessibilityIdentifier("new pane empty")
        }
        .onGeometryChange(for: CGRect.self, of: { $0.frame(in: .global) }) { rect in
            let screen = KeyboardWatch.screenSize
            Log.info("pane pill at \(Int(rect.minX)),\(Int(rect.minY)) \(Int(rect.width))x\(Int(rect.height)) on a \(Int(screen.width))x\(Int(screen.height)) screen, \(items.count) items")
        }
    }

    /// The pane a new pane from the pill goes beside: the one on screen, else the space's focus.
    private var besidePane: String? { shownPane(pages: pages) ?? model.activeSpace?.focus }

    private func newPane(_ kind: PhoneModel.NewPane) {
        guard let beside = besidePane else { return }
        model.newPane(beside: beside, kind)
    }

    /// Checks drive the app through launch environment: `WHEEL_START_PAGE=<n>` focuses the n-th
    /// pane (1-based; `tray` for the last page, with `WHEEL_TRAY_OPEN=<pane>` opening that backgrounded pane in it) as a swipe would, `WHEEL_MENU=<item>,…` runs pane-menu items on the current page (`PaneMenu.drive`), `WHEEL_SETTINGS=1` opens the phone's Settings (`speech` on Speech and voice), `WHEEL_SET=<global|project>:<key>=<value>` writes a setting as a field's Return does (a blank value clears it), `WHEEL_NEW_SPACE=<1|search:<text>|browse:<path>[,<path>]|create:<path>>` opens the New Space sheet and drives it (`NewSpaceSheet.drive`) and `WHEEL_START_ORIENTATION=landscape` rotates (`WHEEL_START_SPACE` is home's); `WHEEL_TYPE`, `WHEEL_SEND` and `WHEEL_ANSWER` are below.
    private func driveFromEnvironment() async {
        #if DEBUG
        let env = ProcessInfo.processInfo.environment
        try? await Task.sleep(for: .seconds(2))
        // `WHEEL_OVERVIEW=1` opens the session overview.
        if env["WHEEL_OVERVIEW"] != nil { openOverview() }
        if env["WHEEL_START_ORIENTATION"] == "landscape",
           let scene = UIApplication.shared.connectedScenes.first as? UIWindowScene {
            Log.info("rotate to landscape")
            scene.requestGeometryUpdate(.iOS(interfaceOrientations: .landscapeRight))
            try? await Task.sleep(for: .seconds(1))
        }
        if env["WHEEL_START_PAGE"] == "tray" {
            Log.info("start page tray")
            openTray = env["WHEEL_TRAY_OPEN"]
            withAnimation { page = Pages.trayID }
        } else if let n = env["WHEEL_START_PAGE"].flatMap(Int.init), case let panes = pages.panes, (1...max(panes.count, 1)).contains(n) {
            Log.info("start page \(n)")
            withAnimation { page = panes[n - 1].id }
        }
        // `WHEEL_TYPE=<text>` pastes the text, then Return, into the shown terminal, or a shown plugin page's terminal embed
        // once it is attached.
        if let text = env["WHEEL_TYPE"] {
            try? await Task.sleep(for: .seconds(1))
            for _ in 0 ..< 30 {
                if model.typeIntoShown(text) { break }
                try? await Task.sleep(for: .seconds(1))
            }
        }
        // `WHEEL_SWIPE=<n>` raises the keyboard in the shown terminal, then swipes to the n-th page and logs what the
        // page's surface holds once the swipe settles.
        if let n = env["WHEEL_SWIPE"].flatMap(Int.init), case let panes = pages.panes, (1...max(panes.count, 1)).contains(n) {
            model.focusShown()
            try? await Task.sleep(for: .seconds(2))
            Log.info("swipe to page \(n)")
            withAnimation { page = panes[n - 1].id }
            try? await Task.sleep(for: .seconds(2))
            model.logShownScreen()
        }
        if let spec = env["WHEEL_SETTINGS"] {
            Log.info("open settings\(spec == "speech" ? " on Speech and voice" : "")")
            settingsShown = SettingsOpening(route: spec == "speech" ? .speech : nil)
        }
        // The gear's Speech and voice actions for a check: "download:<id>" or "remove:<id>", ids v3, v2, vad.
        if let spec = env["WHEEL_SPEECH_DO"], let colon = spec.firstIndex(of: ":"),
           let model = SpeechModels.all.first(where: { $0.id == String(spec[spec.index(after: colon)...]) }) {
            Log.info("speech do \(spec)")
            switch spec[..<colon] {
            case "download": SpeechModels.shared.download(model)
            case "remove": SpeechModels.shared.remove(model)
            default: break
            }
        }
        if let spec = env["WHEEL_SET"], let colon = spec.firstIndex(of: ":"), let eq = spec.firstIndex(of: "="), colon < eq,
           let layer = SettingField.Layer(rawValue: String(spec[..<colon])) {
            if !model.settingsLoaded { model.askSettings(for: model.activeSpace?.id) }
            for _ in 0 ..< 30 where !model.settingsLoaded { try? await Task.sleep(for: .seconds(1)) }
            model.setSetting(SettingField(layer: layer, key: String(spec[spec.index(after: colon)..<eq])), to: String(spec[spec.index(after: eq)...]))
        }
        if let items = env["WHEEL_MENU"] {
            for item in items.split(separator: ",") {
                let panes = model.activeSpace?.root.readingOrder ?? []
                if let current = panes.first(where: { $0.id == page }) ?? panes.first {
                    await PaneMenuDrive.drive(String(item), model: model, pane: current.id, kind: current.kind)
                }
                try? await Task.sleep(for: .seconds(2))
            }
        }
        // `WHEEL_ATTACH=<path>[,<path>]` adds each file to the first agent pane's composer through
        // the same call the document picker makes (HEIC converted, the size checked), once the
        // server has said it takes uploads; `WHEEL_ATTACH_REMOVE=<n>` then takes the n-th chip
        // back once every upload is done, as its ✕ does.
        let firstAgent: () -> (pane: String, agent: String)? = {
            let panes = model.activeSpace?.root.readingOrder ?? []
            return panes.lazy.compactMap { pane -> (String, String)? in
                if case let .agent(agent, _, _) = pane.kind { (pane.id, agent) } else { nil }
            }.first
        }
        if let paths = env["WHEEL_ATTACH"] {
            for _ in 0 ..< 30 where !(model.canAttach && firstAgent() != nil) { try? await Task.sleep(for: .seconds(1)) }
            if let agent = firstAgent(), model.canAttach, let tray = model.trays[agent.pane] {
                let pane = agent.pane
                for path in paths.split(separator: ",") { AttachmentMedia.addFile(URL(fileURLWithPath: String(path)), to: tray) }
                for _ in 0 ..< 120 where !tray.settled { try? await Task.sleep(for: .milliseconds(500)) }
                Log.info("attachments in \(pane): \(tray.chips.map { "\($0.name)=\($0.state)" }.joined(separator: ", "))")
                if let n = env["WHEEL_ATTACH_REMOVE"].flatMap(Int.init), tray.chips.indices.contains(n - 1) {
                    tray.remove(tray.chips[n - 1].id)
                    try? await Task.sleep(for: .seconds(1))
                }
                // `WHEEL_ATTACH_REMOVE_OFFLINE=<n>` takes the n-th chip back once the connection to the
                // Mac drops, as its ✕ does with no Mac to reach.
                if let n = env["WHEEL_ATTACH_REMOVE_OFFLINE"].flatMap(Int.init), tray.chips.indices.contains(n - 1) {
                    for _ in 0 ..< 120 where model.isConnected { try? await Task.sleep(for: .milliseconds(500)) }
                    tray.remove(tray.chips[n - 1].id)
                }
            } else {
                Log.info("WHEEL_ATTACH: no paperclip (server protocol \(model.serverOffer.protocolVersion), agent pane \(firstAgent()?.pane ?? "none"))")
            }
        }
        // `WHEEL_SEND=<text>` types the text into the first agent pane's composer and sends it,
        // with whatever that composer holds, through the same call the send button makes (an
        // empty text sends the attachments alone); `WHEEL_ANSWER=<option id>` answers that
        // pane's oldest waiting request as its button does, once one waits.
        if let text = env["WHEEL_SEND"] {
            for _ in 0 ..< 30 {
                if let agent = firstAgent(), let chat = model.chats[agent.agent] {
                    chat.draft = text
                    model.send(chat, attachments: model.trays[agent.pane])
                    break
                }
                try? await Task.sleep(for: .seconds(1))
            }
        }
        // `WHEEL_DRAFT=<text>` puts the text in the first agent pane's composer without sending it.
        if let text = env["WHEEL_DRAFT"] {
            for _ in 0 ..< 30 {
                if let agent = firstAgent(), let chat = model.chats[agent.agent] {
                    chat.draft = text
                    break
                }
                try? await Task.sleep(for: .seconds(1))
            }
        }
        // `WHEEL_VOICE_SHOT=listening|hearing|speaking|thinking|muted|card|pill|asking` shows voice mode in that state over the
        // first agent pane with no lease and no microphone; `WHEEL_DICTATE_SHOT=1` shows the composer's mic recording.
        if let shot = env["WHEEL_VOICE_SHOT"] ?? env["WHEEL_DICTATE_SHOT"].map({ _ in "dictate" }) {
            for _ in 0 ..< 30 {
                if let agent = firstAgent(), let chat = model.chats[agent.agent], model.voiceOffered {
                    model.demoVoice(chat, pane: agent.pane, shot: shot)
                    break
                }
                try? await Task.sleep(for: .seconds(1))
            }
        }
        // `WHEEL_PLUGIN_PRESS=<component id>[,<component id>…]` presses each component of the first plugin pane, as a tap on
        // it would, once its script has loaded.
        if let ids = env["WHEEL_PLUGIN_PRESS"] {
            for _ in 0 ..< 30 {
                if let link = model.pluginPanes.values.sorted(by: { $0.pane < $1.pane }).first, link.plugin.tree.root != nil {
                    for id in ids.split(separator: ",").map(String.init) {
                        Log.info("plugin pane \(link.pane): press \(id) -> \(link.plugin.press(component: id))")
                    }
                    break
                }
                try? await Task.sleep(for: .seconds(1))
            }
        }
        if let choice = env["WHEEL_ANSWER"] {
            for _ in 0 ..< 120 {
                if let perm = model.perms.first {
                    model.answer(perm, choice)
                    break
                }
                try? await Task.sleep(for: .seconds(1))
            }
        }
        #endif
    }
}

/// The one header a page that is neither an agent chat nor a browser draws, laid out as the chat's (HANDOFF.md §4.2): a round back button,
/// a pill with the pane's icon, its name over the space (a tap opens the panes list), and the menu it is given.
struct PageHeader<Menu: View>: View {
    let title: String
    let subtitle: String
    var kind: PaneKind?
    let back: () -> Void
    var switcher: (() -> Void)?
    @ViewBuilder var menu: () -> Menu

    var body: some View {
        HStack(spacing: Racks.Space.gapSmall) {
            Button(action: back) {
                Image(systemName: "chevron.left").font(.system(size: Racks.Chat.backIcon, weight: .semibold))
                    .frame(width: Racks.Chat.headerControl, height: Racks.Chat.headerControl)
                    .racksControl(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Back")
            .accessibilityIdentifier("page back")
            Button { switcher?() } label: {
                HStack(spacing: Racks.Space.gapSmall) {
                    if let kind { PaneIcon(kind: kind) }
                    VStack(alignment: .leading, spacing: 0) {
                        Text(title).racksFont(.headerTitle).foregroundStyle(Racks.Tone.textPrimary.color)
                        if !subtitle.isEmpty {
                            Text(subtitle).racksFont(.headerSubtitle).foregroundStyle(Racks.Tone.textSecondary.color)
                        }
                    }
                    .lineLimit(1)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, Racks.Space.gapLarge)
                .frame(maxWidth: .infinity, minHeight: Racks.Chat.headerControl)
                .racksControl(Capsule())
            }
            .buttonStyle(.plain)
            .disabled(switcher == nil)
            .accessibilityIdentifier("page title")
            .accessibilityLabel(subtitle.isEmpty ? title : "\(title), \(subtitle)")
            .accessibilityHint(switcher == nil ? "" : "Shows the space's panes")
            menu()
        }
        .padding(.horizontal, Racks.Chat.headerSide)
        .padding(.vertical, Racks.Space.gap)
        .overlay(alignment: .bottom) { Racks.Tone.lineSeparator.color.frame(height: Racks.Chat.hairline) }
    }

}

/// The round ⋯ the overview's header draws.
struct PageMore: View {
    var body: some View {
        Image(systemName: "ellipsis").font(.system(size: Racks.Chat.moreIcon, weight: .semibold))
            .frame(width: Racks.Chat.headerControl, height: Racks.Chat.headerControl)
            .racksControl(Circle())
    }
}

extension PageHeader where Menu == EmptyView {
    init(title: String, subtitle: String, back: @escaping () -> Void) {
        self.init(title: title, subtitle: subtitle, kind: nil, back: back, switcher: nil) { EmptyView() }
    }
}

/// The server is not answering: the pages show what it last said, and nothing on them reaches it.
struct UnreachableNotice: View {
    let server: String

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "wifi.exclamationmark").foregroundStyle(.orange)
            VStack(alignment: .leading, spacing: 2) {
                Text("Cannot reach \(server)").font(.subheadline.weight(.semibold))
                Text("Reconnecting…").font(.footnote).foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(12)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
        .allowsHitTesting(false)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("server unreachable")
    }
}

/// A plugin pane's page: the script's view, and over its top edge the script's last failure while it lasts, as the
/// Mac shows it in the pane's header. The line lies over the view, so nothing in the view moves when it comes or goes;
/// the last good view stays under it.
/// wheeld is older than this app: it lacks ops this app sends, so what needs them is hidden until
/// wheeld restarts, which the phone cannot do (ADR-0050).
struct ServerBehindNotice: View {
    let model: PhoneModel

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "arrow.clockwise.circle").foregroundStyle(.orange)
            VStack(alignment: .leading, spacing: 2) {
                Text("wheeld on \(model.serverName) is older than this app").font(.subheadline.weight(.semibold))
                Text("Restart wheeld there to turn on what it lacks.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button { model.closeServerBehind() } label: {
                Image(systemName: "xmark").frame(width: 44, height: 44)
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .accessibilityLabel("Close")
            .padding(.top, -12).padding(.trailing, -12)
        }
        .padding(12)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
        .accessibilityIdentifier("server behind")
    }
}

/// The row of a space's plugin views: one chip each, the icon and title; the shown one is filled.
private struct ViewStrip: View {
    let views: [ViewInfo]
    let shown: String?
    let open: (ViewInfo) -> Void

    var body: some View {
        if !views.isEmpty {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: Racks.Space.gapSmall) {
                    ForEach(views) { view in
                        let on = view.address == shown
                        Button { open(view) } label: {
                            HStack(spacing: 6) {
                                Image(systemName: view.icon)
                                Text(view.title).lineLimit(1)
                            }
                            .racksFont(.headerSubtitle)
                            .foregroundStyle(Racks.Tone.textPrimary.color)
                            .padding(.horizontal, Racks.Space.gapLarge)
                            .frame(minHeight: Racks.Chat.headerControl)
                            .background((on ? Racks.Tone.surfaceSelected : Racks.Tone.surfaceControl).color, in: Capsule())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(view.title)
                        .accessibilityIdentifier("view \(view.id)")
                        .accessibilityAddTraits(on ? .isSelected : [])
                    }
                }
                .padding(.horizontal, Racks.Chat.headerSide)
                .padding(.vertical, Racks.Space.gapSmall)
            }
            .accessibilityIdentifier("space views")
        }
    }
}

/// A plugin view over the whole window: the page of its script, with the strip that switches to another view and the
/// back that returns to the space. The view's script and backend are its pane's: the page runs as a pane script does.
private struct ViewWindow: View {
    let model: PhoneModel
    let space: String
    let views: [ViewInfo]
    let shown: ViewInfo
    let open: (ViewInfo) -> Void
    let close: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: Racks.Space.gapSmall) {
                Button(action: close) {
                    Image(systemName: "chevron.left").font(.system(size: Racks.Chat.backIcon, weight: .semibold))
                        .frame(width: Racks.Chat.headerControl, height: Racks.Chat.headerControl)
                        .racksControl(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Back")
                .accessibilityIdentifier("view back")
                ViewStrip(views: views, shown: shown.address, open: open)
            }
            .padding(.leading, Racks.Chat.headerSide)
            .overlay(alignment: .bottom) { Racks.Tone.lineSeparator.color.frame(height: Racks.Chat.hairline) }
            if let link = model.viewLink(for: shown, space: space) {
                PluginPage(model: model, pane: shown.address, plugin: link.plugin)
                    .id(shown.address)
                    .accessibilityIdentifier("view page \(shown.id)")
            } else {
                ContentUnavailableView("No connection", systemImage: "wifi.slash").frame(maxHeight: .infinity)
            }
        }
        .onAppear { Log.info("view \(shown.address) shown") }
    }
}

private struct PluginPage: View {
    let model: PhoneModel
    /// The plugin pane's id.
    let pane: String
    let plugin: PluginPane

    var body: some View {
        PluginPaneView(pane: plugin)
            .environment(\.paneEmbed, { embed in AnyView(PluginEmbed(model: model, host: pane, embed: embed)) })
            .environment(\.paneVideoStream, { stream, input in model.videoStreams.view(pane: pane, stream: stream, input: input) })
            .environment(\.chatLinks, model.links)
            .overlay(alignment: .top) {
                if let error = plugin.error {
                    Text(error)
                        .font(.footnote)
                        .foregroundStyle(Color(red: 0xe0 / 255, green: 0x71 / 255, blue: 0x5f / 255))
                        .lineLimit(2)
                        .truncationMode(.tail)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 6)
                        .background(.regularMaterial)
                        .accessibilityIdentifier("plugin.error")
                }
            }
    }
}

/// A pane a plugin pane's view shows inside itself (`Terminal{pane}` or `AgentChat{pane}`, ADR-0042), drawn as its own
/// page draws it, at the height the script gave, or an artifact (`WebView{artifact}`, ADR-0047) as a web pane draws it. A
/// pane that is gone or holds the other kind says so.
private struct PluginEmbed: View {
    let model: PhoneModel
    /// The plugin pane whose page this is.
    let host: String
    let embed: PaneEmbed

    var body: some View {
        let kind = model.kind(ofPane: embed.pane)
        Group {
            switch (embed.kind, kind) {
            case (.artifact, _):
                model.artifactEmbed(host: host, name: embed.pane)
            case let (.agentChat, .agent(agent, harness, _)?) where model.chats[agent] != nil:
                AgentPane(model: model, pane: embed.pane, agent: agent, harness: harness, chat: model.chats[agent]!)
            case let (.terminal, .terminal(term, _)?):
                // A new identity per term: a pane that starts another shell gets a new surface.
                TerminalEmbed(model: model, host: host, term: term).id(term)
            default:
                note(kind == nil ? "Pane \(embed.pane) is gone" : "Pane \(embed.pane) holds no \(embed.kind == .terminal ? "terminal" : "agent")")
            }
        }
        .onChange(of: "\(embed.pane) \(kind?.name ?? "gone")", initial: true) { _, shown in Log.info("plugin embed \(embed.kind.rawValue) \(shown)") }
    }

    private func note(_ text: String) -> some View {
        Text(text)
            .font(.footnote)
            .foregroundStyle(.secondary)
            .lineLimit(1)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

}

/// A terminal pane inside a plugin pane's page, or a mirror's page of its source terminal: a Ghostty surface of its own,
/// never the terminal page's (one surface draws in one view), streamed while the page is on screen and sizing the shell
/// while the page is the one shown.
struct TerminalEmbed: View {
    let model: PhoneModel
    @StateObject private var terminal: PhoneTerminal

    var keys = true

    init(model: PhoneModel, host: String, term: String, keys: Bool = true) {
        self.keys = keys
        self.model = model
        _terminal = StateObject(wrappedValue: model.embedTerminal(host: host, term: term))
    }

    var body: some View {
        TerminalPage(model: model, terminal: terminal, termState: terminal.view, keys: keys)
            .onAppear { model.embedShown(terminal) }
            .onDisappear { model.embedHidden(terminal) }
    }
}

/// A terminal pane's own page: the model's surface for the term, made when the page appears, so body sends nothing.
private struct TerminalPageSurface: View {
    let model: PhoneModel
    let term: String

    var body: some View {
        Group {
            if let terminal = model.terminals[term] {
                TerminalPage(model: model, terminal: terminal, termState: terminal.view)
            } else {
                Color.clear
            }
        }
        .onAppear { model.pageAppeared(term) }
    }
}

/// What a page shows until the agent and web panes land.
private struct PanePlaceholder: View {
    let id: String
    let kind: PaneKind

    var body: some View {
        VStack(spacing: 8) {
            PaneTile(kind).image(size: 40).accessibilityHidden(true)
            Text(kind.name).font(.title2)
            Text(id).font(.caption).foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(.quaternary.opacity(0.4))
    }
}

/// The pages of the shown space: grid panes in reading order, then each popped window's panes,
/// then, only when the tray holds any, one last page listing the backgrounded panes.
private struct Pages {
    /// The tray page's tag: no pane has this id.
    static let trayID = "tray"

    let grid: [(id: String, kind: PaneKind)]
    let popped: [(id: String, kind: PaneKind)]
    let tray: [(id: String, kind: PaneKind)]

    /// The pages of `space`, less the `pinned` panes the sheet draws.
    init(_ space: SpaceInfo?, pinned: [String] = []) {
        let leaving = Set(pinned)
        grid = (space?.root.readingOrder ?? []).filter { !leaving.contains($0.id) }
        popped = (space?.popped.flatMap(\.readingOrder) ?? []).filter { !leaving.contains($0.id) }
        tray = (space?.backgrounded.flatMap(\.panes) ?? []).filter { !leaving.contains($0.id) }
    }

    var panes: [(id: String, kind: PaneKind)] { grid + popped }
    var count: Int { panes.count + (tray.isEmpty ? 0 : 1) }

    /// Each page's place in order, `grid`, `popped` or `tray`, the current one in brackets and the tray's needs-you mark
    /// as `tray!`: `grid [popped] tray!`.
    func positions(current: Int, trayNeedsYou: Bool) -> String {
        let kinds = grid.map { _ in "grid" } + popped.map { _ in "popped" } + (tray.isEmpty ? [] : [trayNeedsYou ? "tray!" : "tray"])
        return kinds.enumerated().map { i, kind in i == current ? "[\(kind)]" : kind }.joined(separator: " ")
    }

    /// Every page's id in order, the tray page last.
    var pageIDs: [String] { panes.map(\.id) + (tray.isEmpty ? [] : [Self.trayID]) }

    func index(of page: String?) -> Int {
        if page == Self.trayID, !tray.isEmpty { return panes.count }
        return panes.firstIndex { $0.id == page } ?? 0
    }
}

/// The last page: one row per backgrounded pane, its own icon and title and nothing else. A tap
/// opens the pane in place; its own header's back returns to the list.
private struct BackgroundedPage<Content: View>: View {
    let model: PhoneModel
    let tray: [(id: String, kind: PaneKind)]
    @Binding var open: String?
    /// The list's header back: home.
    let back: () -> Void
    @ViewBuilder let content: ((id: String, kind: PaneKind)) -> Content

    var body: some View {
        if let id = open, let pane = tray.first(where: { $0.id == id }) {
            content(pane)
        } else {
            VStack(spacing: 0) {
                PageHeader(title: "Backgrounded panes", subtitle: model.activeSpace?.name ?? "", back: back)
                list
            }
        }
    }

    private var list: some View {
        List(tray, id: \.id) { pane in
            Button { Log.info("tray: open \(pane.id)"); open = pane.id } label: {
                HStack(spacing: 12) {
                    PaneIcon(kind: pane.kind)
                    Text(model.mirror(pane.id)?.title ?? PhoneCommands.paneName(pane.kind, status: nil) ?? pane.id)
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    Spacer()
                }
            }
            .accessibilityIdentifier("tray row \(pane.id)")
        }
        .listStyle(.plain)
        .accessibilityIdentifier("tray list")
    }
}

/// The colour every area wears where a horizontal swipe changes the pane: the agent and terminal
/// pages, the terminal's key row and the composer. A web page is not tinted: its
/// horizontal scrollers cannot be told from the rest of it.
enum SwipeArea {
    static let tint = Color.primary.opacity(0.08)
}

/// Keeps `up` true while an on-screen keyboard covers part of the screen, for the pane pill to hide (HANDOFF.md §4.1).
private struct KeyboardWatch: ViewModifier {
    @Binding var up: Bool

    func body(content: Content) -> some View {
        content
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { note in
                let frame = (note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect) ?? .zero
                let responder = FirstResponder.find()
                Log.info("keyboard up, top \(Int(frame.minY.rounded())), for \(responder.map { String(describing: type(of: $0)) } ?? "none")")
                // Only a text field's keyboard counts: an opening menu takes first responder and posts this notice too,
                // and hiding the pill then would close the + menu. A hardware keyboard reports a frame below the screen.
                // A field on a web page answers as its `WKWebView`, which takes no key input itself.
                up = (responder is UIKeyInput || responder is WKWebView) && Self.coversScreen(frame)
            }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in up = false }
            .onChange(of: up) { _, up in Log.info("pane pill \(up ? "hidden: keyboard up" : "shown")") }
    }

    /// The home indicator's inset. The window's, because a view's safe area also holds the keyboard's height.
    static var homeInset: CGFloat {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        return scenes.flatMap(\.windows).first(where: \.isKeyWindow)?.safeAreaInsets.bottom ?? 0
    }

    /// The screen's size in points; zero before a scene connects.
    static var screenSize: CGSize {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        return scenes.first?.screen.bounds.size ?? .zero
    }

    private static func coversScreen(_ frame: CGRect) -> Bool {
        let height = screenSize.height
        return frame.height > 0 && (height == 0 || frame.minY < height)
    }
}

/// The view that holds the keyboard, for the log line that says which view raised it.
@MainActor enum FirstResponder {
    private static weak var found: UIResponder?

    static func find() -> UIResponder? {
        found = nil
        UIApplication.shared.sendAction(#selector(UIResponder.wheelReportFirstResponder), to: nil, from: nil, for: nil)
        return found
    }

    fileprivate static func report(_ responder: UIResponder) { found = responder }
}

extension UIResponder {
    @MainActor @objc fileprivate func wheelReportFirstResponder() { FirstResponder.report(self) }
}

/// While the pages run edge to edge (`bleed`), what a page that is not a browser keeps clear of as it slides past.
private struct PageFrame {
    let bleed: Bool
    let top: CGFloat
    let bottom: CGFloat
    let pill: Bool

    /// The browser toolbar rides on the home indicator's edge when the page fills the screen.
    var browserLift: CGFloat { bleed ? max(bottom, Racks.Browser.gap) : Racks.Browser.gap }
    var keptTop: CGFloat { bleed ? top : 0 }
    var keptBottom: CGFloat { bleed && pill ? Racks.Pill.top + Racks.Pill.height + Racks.Pill.bottom : 0 }
}

/// The browser toolbar's round ⋯.
private struct BrowserMore: View {
    var body: some View {
        Image(systemName: "ellipsis").font(.system(size: Racks.Browser.icon, weight: .semibold))
            .foregroundStyle(Racks.Tone.textPrimary.color)
            .frame(width: Racks.Browser.bar, height: Racks.Browser.bar)
            .contentShape(Circle())
            .floating(Circle())
            .accessibilityIdentifier("browser-more")
    }
}
