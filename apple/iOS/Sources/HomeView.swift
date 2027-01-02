import SwiftUI
import WheelKit
import WheelUI

/// Home, where the phone opens (HANDOFF.md R1): each paired server as a header with its glyph, name and ⋯, each of its
/// sessions as a grey section header with ⊕ (new space) and ⌄ (collapse), and under it a card of the session's spaces.
/// A row is the space's focused pane as a tile (stacked when the space holds more panes, an orange dot while an agent
/// needs the person), its name, ••• while an agent works, and a chevron; a tap opens the space. The bottom bar holds
/// Settings, search and the eye (the agents, with an orange dot while one waits).
struct HomeView: View {
    let model: PhoneModel
    let servers: ServerList
    @State private var collapsed: Set<String> = []
    @State private var searching = false
    /// The machine whose page is shown.
    @State private var page: ObjectIdentifier?
    @State private var search = ""
    @FocusState private var searchFocused: Bool
    /// Home shows each machine's agents instead of its sessions: the eye toggles it.
    @State private var agentMode = false
    /// The request whose sheet is open.
    @State private var requestShown: RequestShown?
    /// The gear's Settings while it is open: each opening is a new sheet, so the machine it opens on
    /// (a check's launch variable) is the one it starts with.
    @State private var settingsShown: SettingsOpening?
    /// The machine whose ⋯ › Settings is open.
    @State private var machineOpen: PhoneModel?
    @State private var addServerOpen = false
    @State private var forgetting: PhoneModel?
    @State private var naming: NewSession?
    @State private var newSessionName = ""
    @State private var renaming: SpaceRename?
    @State private var renamingSession: SessionRename?
    /// The space row or session heading being dragged, and the place under it.
    @State private var dragged: HomeDragged?
    @State private var aimed: HomeAim?
    @State private var pointer: DragPointer?

    var body: some View {
        VStack(spacing: 0) {
            if searching {
                searchField.padding(.horizontal, Racks.Space.listSide).padding(.bottom, Racks.Space.gapLarge)
            }
            // The pages stay mounted under the search, so closing it returns to the same machine and scroll position.
            ZStack {
                VStack(spacing: 0) {
                    if servers.servers.count > 1 { chipStrip }
                    pages
                }
                .opacity(searching ? 0 : 1)
                .allowsHitTesting(!searching)
                .accessibilityHidden(searching)
                if searching { results }
            }
        }
        .onAppear { if page == nil { page = ObjectIdentifier(servers.servers.first ?? servers.adding) } }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("home")
        // With no host the pages are zero points tall, which would squeeze the empty state to nothing.
        .frame(maxHeight: .infinity)
        .background(Racks.Tone.bgList.color.ignoresSafeArea())
        .overlay {
            if servers.servers.isEmpty {
                ContentUnavailableView {
                    Label("No Remote Hosts", systemImage: "server.rack")
                } actions: {
                    Button("Add Remote Host") { addServerOpen = true }
                        .buttonStyle(.borderedProminent)
                        .accessibilityIdentifier("add remote host")
                }
            }
        }
        .overlay(alignment: .bottom) {
            if let dragged, dragged.space != nil, let server = servers.servers.first(where: { ObjectIdentifier($0) == dragged.server }) {
                newSessionTarget(server)
            } else if !servers.servers.isEmpty {
                bottomBar
            }
        }
        .preferredColorScheme(.dark)
        .onChange(of: shownSummary, initial: true) { _, summary in Log.info("home: shown, \(summary)") }
        .sheet(item: $requestShown) { shown in
            RequestSheet(perm: shown.perm, name: shown.model.askerName(shown.perm.agent), mcp: shown.perm.mcpCard(machine: shown.model.serverName), logo: shown.model.mcpLogo) { perm, choice in
                shown.model.answer(perm, choice)
                requestShown = nil
            }
            .presentationDetents([.large])
            .presentationDragIndicator(.visible)
        }
        .sheet(item: $settingsShown) { opening in
            SettingsView(servers: servers, opening: opening.route)
        }
        .sheet(item: $machineOpen) { server in
            NavigationStack {
                MachinePage(model: server, servers: servers)
                    .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { machineOpen = nil } } }
            }
        }
        .sheet(isPresented: $addServerOpen, onDismiss: { servers.cancelAdding() }) {
            AddHostView(model: servers.adding, servers: servers, adding: true)
        }
        .onChange(of: ObjectIdentifier(servers.adding)) { _, _ in addServerOpen = false }
        .alert("Forget \(forgetting?.serverName ?? "")?", isPresented: Binding(get: { forgetting != nil }, set: { if !$0 { forgetting = nil } })) {
            Button("Forget", role: .destructive) { if let forgetting { servers.remove(forgetting) } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("The phone stops connecting to it. Pairing again takes a new code from that server.")
        }
        .alert("New session", isPresented: Binding(get: { naming != nil }, set: { if !$0 { naming = nil } })) {
            TextField("Name", text: $newSessionName).accessibilityIdentifier("session name field")
            Button("Cancel", role: .cancel) {}
            Button("Create") {
                guard let naming else { return }
                if let space = naming.space {
                    naming.server.moveSpace(space, toNewSession: newSessionName)
                } else {
                    servers.show(naming.server)
                    naming.server.newSession(named: newSessionName, open: servers.opening("new session", of: naming.server))
                }
            }
        }
        .modifier(SpaceDialogs(renaming: $renaming))
        .alert("Rename session", isPresented: Binding(get: { renamingSession != nil }, set: { if !$0 { renamingSession = nil } })) {
            TextField("Name", text: Binding(get: { renamingSession?.name ?? "" }, set: { renamingSession?.name = $0 }))
                .accessibilityIdentifier("session rename field")
            Button("Cancel", role: .cancel) {}
            Button("Rename") { if let renamingSession { renamingSession.server.renameSession(renamingSession.session, to: renamingSession.name) } }
        }
        // A layout or connection that changes under a drag can rebuild the lifted row, and lose the word that the drag ended.
        .onChange(of: servers.servers.map { $0.isConnected ? $0.sessions.map { [$0.id] + $0.spaces } : nil }) { _, _ in endDrag() }
        // Home runs space and session ops on any server; a refusal lands on that server's model.
        .alert("Could not make the change", isPresented: Binding(get: { refused != nil }, set: { if !$0 { refused?.spaceError = nil } })) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(refused?.spaceError ?? "")
        }
        // A pane op lost with its connection is told here when its page is already left.
        .alert("Could not change the pane", isPresented: Binding(get: { lostPane != nil }, set: { if !$0 { lostPane?.menuError = nil } })) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(lostPane?.menuError ?? "")
        }
        .task { await driveFromEnvironment() }
    }

    /// One machine per page: swiping pages between machines, and each page scrolls on its own.
    private var pages: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 0) {
                ForEach(servers.servers) { server in
                    ScrollView {
                        VStack(alignment: .leading, spacing: 0) { page(server, query: nil) }
                            .frame(maxWidth: .infinity)
                            .padding(.horizontal, Racks.Space.listSide)
                            .padding(.bottom, Self.barHeight + Self.barFade)
                    }
                    .scrollDismissesKeyboard(.immediately)
                    .modifier(DragScroll(dragging: dragged?.server == ObjectIdentifier(server), foot: Self.barHeight, pointer: $pointer))
                    .containerRelativeFrame(.horizontal)
                    .id(ObjectIdentifier(server))
                    .accessibilityIdentifier("machine page \(server.serverName)")
                }
            }
            .scrollTargetLayout()
        }
        .scrollTargetBehavior(.paging)
        .scrollIndicators(.hidden)
        .scrollPosition(id: $page)
    }

    /// While search is open: the matches of every machine in one list, each under its machine's name.
    private var results: some View {
        let shown = servers.servers.filter { query.isEmpty || hasMatch($0) }
        return ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(shown) { server in
                    if agentMode {
                        VStack(alignment: .leading, spacing: 0) {
                            hostHeader(server)
                            page(server, query: query)
                        }
                    } else {
                        host(server, query: query)
                    }
                }
                if shown.isEmpty, !query.isEmpty {
                    Text("No matches for “\(query)”").racksFont(.caption)
                        .foregroundStyle(Racks.Tone.textTertiary.color)
                        .frame(maxWidth: .infinity).padding(.vertical, 24)
                        .accessibilityIdentifier("no matches")
                }
            }
            .padding(.horizontal, Racks.Space.listSide)
            .padding(.bottom, Self.barHeight + Self.barFade)
        }
        .scrollDismissesKeyboard(.immediately)
        .accessibilityIdentifier("search results")
    }

    // MARK: Search

    /// What the list is narrowed to, empty while search is closed.
    private var query: String { searching ? search.trimmingCharacters(in: .whitespaces) : "" }

    /// Whether the machine is named by the query or has anything the shown view would list for it.
    private func hasMatch(_ server: PhoneModel) -> Bool {
        if SpaceSearch.matches(query, [server.serverName]) { return true }
        if agentMode { return server.agentRows(scope: .all).contains { matches($0, of: server, query: query) } }
        return server.sessions.contains { shows($0, of: server, query: query) }
    }

    /// A session is listed when the query names it or its machine, spaces or none, or finds one of its spaces.
    private func shows(_ session: SessionInfo, of server: PhoneModel, query: String) -> Bool {
        SpaceSearch.matches(query, [session.name, server.serverName]) || !listed(session, of: server, query: query).isEmpty
    }

    /// An agent is found by its title, program, space, session, machine or folder.
    private func matches(_ row: AgentRow, of server: PhoneModel, query: String) -> Bool {
        let title = row.space.paneNames[row.pane] ?? server.chats[row.agent]?.title ?? ""
        let session = server.sessions.first { $0.spaces.contains(row.space.id) }?.name ?? ""
        return SpaceSearch.matches(query, [title, row.agent, row.harness, row.space.name, session, server.serverName,
                                           SpaceSearch.folder(row.space.dir(of: row.pane))])
    }

    /// The first server whose last space or session op wheeld refused.
    private var refused: PhoneModel? { servers.servers.first { $0.spaceError != nil } }
    private var lostPane: PhoneModel? { servers.servers.first { $0.menuError != nil } }

    // MARK: Machine chips

    /// A strip of the machines, plain: its glyph left of its name, the shown one raised, one that is not connected dimmer.
    private var chipStrip: some View {
        ScrollView(.horizontal) {
            HStack(spacing: Racks.Space.gap) {
                ForEach(servers.servers) { server in
                    let id = ObjectIdentifier(server)
                    let on = id == page
                    Button {
                        withAnimation { page = id }
                    } label: {
                        HStack(spacing: 6) {
                            Image(systemName: ServerMark.symbol(host: server.host)).font(.system(size: 15))
                            Text(server.serverName).racksFont(.caption).lineLimit(1)
                        }
                        .foregroundStyle((on ? Racks.Tone.textPrimary : Racks.Tone.textSecondary).color)
                        .padding(.horizontal, 12)
                        .frame(height: 36)
                        .background((on ? Racks.Tone.surfaceSelected : Racks.Tone.surfaceControl).color, in: Capsule())
                        .opacity(server.isConnected ? 1 : 0.5)
                        .overlay(alignment: .topTrailing) {
                            Circle().fill(Racks.Tone.needsYou.color).frame(width: 10, height: 10)
                                .opacity(server.needsYouCount > 0 ? 1 : 0)
                                .accessibilityHidden(true)
                        }
                    }
                    .buttonStyle(.plain)
                    .accessibilityValue(server.needsYouCount > 0 ? "needs you" : "")
                    .accessibilityIdentifier("machine chip \(server.serverName)")
                    .accessibilityAddTraits(on ? .isSelected : [])
                }
            }
            .padding(.horizontal, Racks.Space.listSide)
        }
        .scrollIndicators(.hidden)
        .frame(height: Racks.Space.hitTarget)
        .padding(.bottom, Racks.Space.gap)
    }

    // MARK: Hosts and sessions

    /// A machine's page: its sessions and spaces, or its agents.
    @ViewBuilder private func page(_ server: PhoneModel, query: String?) -> some View {
        if agentMode {
            VStack(alignment: .leading, spacing: 0) {
                MachineAgentsView(model: server, include: { matches($0, of: server, query: query ?? "") }, open: { row in
                    Log.info("home agents: open \(row.agent) in \(row.space.id)/\(row.pane)")
                    server.focus(space: row.space.id, pane: row.pane)
                    servers.show(server)
                    servers.leaveHome("agent row \(row.agent) on \(server.serverName)")
                }, request: { row, perm in
                    Log.info("home agents: request \(perm.id) of \(row.agent)")
                    requestShown = RequestShown(model: server, perm: perm)
                })
            }
            .padding(.top, 8)
            .transition(.opacity.combined(with: .offset(y: -8)))
        } else {
            host(server, query: query)
                .transition(.opacity)
        }
    }

    private func host(_ server: PhoneModel, query: String?) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            hostHeader(server)
            if server.showsServerBehind { ServerBehindNotice(model: server).padding(.bottom, Racks.Space.gap) }
            ForEach(server.sessions.filter { shows($0, of: server, query: query ?? "") }) { session in
                sessionSection(session, of: server, query: query)
            }
            if server.isConnected, server.sessions.isEmpty {
                Text("No sessions").racksFont(.caption)
                    .foregroundStyle(Racks.Tone.textTertiary.color)
                    .padding(.vertical, Racks.Space.gap)
            }
        }
        .opacity(server.isConnected ? 1 : 0.5)
    }

    private func hostHeader(_ server: PhoneModel) -> some View {
        HStack(spacing: Racks.Space.gapLarge) {
            Image(systemName: ServerMark.symbol(host: server.host))
                .font(.system(size: 22))
                .foregroundStyle(Racks.Tone.textSecondary.color)
                .frame(width: 34)
            Text(server.serverName).racksFont(.hostName)
                .foregroundStyle(Racks.Tone.textPrimary.color)
                .lineLimit(1)
            if !server.isConnected {
                Text(connectionText(server)).racksFont(.caption)
                    .foregroundStyle(Racks.Tone.textTertiary.color)
                    .lineLimit(1)
            }
            Spacer(minLength: 8)
            hostMenu(server)
        }
        .frame(minHeight: Racks.Space.hitTarget)
        .padding(.top, 20)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("host \(server.serverName)")
    }

    private func hostMenu(_ server: PhoneModel) -> some View {
        Menu {
            Button("New Session", systemImage: "plus") {
                askSessionName(for: server)
            }
            .disabled(!server.isConnected)
            Button("Settings", systemImage: "gearshape") { machineOpen = server }
            Button("Add Remote Host…", systemImage: "plus") { addServerOpen = true }
            Divider()
            Button("Forget Server", systemImage: "xmark", role: .destructive) { forgetting = server }
        } label: {
            Image(systemName: "ellipsis").font(.system(size: 17, weight: .semibold))
                .foregroundStyle(Racks.Tone.textSecondary.color)
                .frame(width: Racks.Space.hitTarget, height: Racks.Space.hitTarget)
                .contentShape(Rectangle())
        }
        .accessibilityLabel("\(server.serverName) menu")
        .accessibilityIdentifier("host menu \(server.serverName)")
    }

    private func sessionSection(_ session: SessionInfo, of server: PhoneModel, query: String?) -> some View {
        let key = "\(ObjectIdentifier(server).hashValue)/\(session.id)"
        // A search shows every match, so nothing folds during one.
        let folded = collapsed.contains(key) && query == nil
        let spaces = listed(session, of: server, query: query ?? "")
        return VStack(alignment: .leading, spacing: 0) {
            let aimsHeading = aims(server, session, .session) || aimsReorder(server, session)
            HStack(spacing: 0) {
                // A folded session hides the row that would show it.
                if folded, spaces.contains(where: { space in space.allPanes.contains { server.sounds($0.id) } }) {
                    SoundMark().padding(.trailing, 6)
                }
                Text(session.name).racksFont(.sectionHeader)
                    .foregroundStyle(Racks.Tone.textSecondary.color)
                    .lineLimit(1)
                Spacer(minLength: 8)
                Button { newSpace(in: session, of: server) } label: {
                    Image(systemName: "plus.circle").font(.system(size: 19))
                        .frame(width: Racks.Space.hitTarget, height: Racks.Space.hitTarget)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("New space in \(session.name)")
                .accessibilityIdentifier("new space \(session.name)")
                .disabled(!server.isConnected)
                Button {
                    if collapsed.contains(key) { collapsed.remove(key) } else { collapsed.insert(key) }
                    Log.info("home: \(session.name) \(collapsed.contains(key) ? "collapsed" : "expanded")")
                } label: {
                    Image(systemName: "chevron.down").font(.system(size: 15, weight: .semibold))
                        .rotationEffect(.degrees(folded ? -90 : 0))
                        .frame(width: Racks.Space.hitTarget, height: Racks.Space.hitTarget)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel(folded ? "Expand \(session.name)" : "Collapse \(session.name)")
                .accessibilityIdentifier("collapse \(session.name)")
                .disabled(query != nil)
            }
            .buttonStyle(.plain)
            .foregroundStyle(Racks.Tone.textSecondary.color)
            .padding(.leading, Racks.Space.listSide)
            .background(Racks.Tone.surfaceSelected.color.opacity(aimsHeading ? 1 : 0), in: Capsule())
            // The heading's empty middle takes the hold too.
            .contentShape(Rectangle())
            .contentShape([.contextMenuPreview, .dragPreview], Capsule())
            .modifier(HomeDragSource(id: session.id, enabled: reorders(server), began: {
                began(.session(session.id), of: server)
            }, ended: endDrag))
            .contextMenu { sessionActions(session, of: server) }
            .accessibilityActions { sessionMoveActions(session, of: server) }
            .modifier(HomeDropSite(pointer: $pointer, delegate: drop(on: server, session) { _ in .session }))
            .padding(.top, Racks.Space.gapLarge)
            if !folded {
                VStack(spacing: 0) {
                    if spaces.isEmpty {
                        Text("No spaces")
                            .racksFont(.caption)
                            .foregroundStyle(Racks.Tone.textTertiary.color)
                            .frame(maxWidth: .infinity, minHeight: Racks.Space.homeRow)
                            .contentShape(Rectangle())
                            .modifier(HomeDropSite(pointer: $pointer, delegate: drop(on: server, session) { _ in .session }))
                    }
                    ForEach(Array(spaces.enumerated()), id: \.element.id) { i, space in
                        if i > 0 {
                            Racks.Tone.lineDivider.color.frame(height: 1)
                                .padding(.leading, Racks.Space.listSide + Racks.Space.tile + Racks.Space.gapLarge)
                                .padding(.trailing, Racks.Space.listSide)
                        }
                        row(space, of: server)
                            .overlay(alignment: .top) { insertionLine.opacity(aims(server, session, .row(.before(space.id))) ? 1 : 0) }
                            .overlay(alignment: .bottom) { insertionLine.opacity(aims(server, session, .row(.after(space.id))) ? 1 : 0) }
                            .modifier(HomeDropSite(pointer: $pointer, delegate: drop(on: server, session) { point in
                                .row(point.y < Self.rowHeight / 2 ? .before(space.id) : .after(space.id))
                            }))
                            .accessibilityActions { moveActions(space, in: session, of: server) }
                    }
                }
                .padding(.vertical, 4)
                .background(Racks.Tone.surfaceCard.color, in: RoundedRectangle(cornerRadius: 26, style: .continuous))
                .overlay {
                    RoundedRectangle(cornerRadius: 26, style: .continuous)
                        .strokeBorder(Racks.Tone.accent.color, lineWidth: 2)
                        .opacity(aims(server, session, .session) ? 1 : 0)
                        .allowsHitTesting(false)
                }
            }
        }
        .overlay(alignment: .top) { insertionLine.opacity(aims(server, session, .reorder(.before(session.id))) ? 1 : 0) }
        .overlay(alignment: .bottom) {
            insertionLine.offset(y: Racks.Space.gapLarge / 2).opacity(aims(server, session, .reorder(.after(session.id))) ? 1 : 0)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("session \(session.name)")
    }

    private func newSpace(in session: SessionInfo, of server: PhoneModel) {
        Log.info("home: new space in \(session.id) on \(server.serverName)")
        servers.show(server)
        server.selectSession(session.id)
        server.newSpace(open: servers.opening("new space", of: server))
    }

    @ViewBuilder private func sessionActions(_ session: SessionInfo, of server: PhoneModel) -> some View {
        Group {
            Button("New Space", systemImage: "plus.circle") { newSpace(in: session, of: server) }
            Button("Rename Session", systemImage: "pencil") {
                renamingSession = SessionRename(server: server, session: session.id, name: session.name)
            }
            // Where a heading cannot be dragged, the menu moves it.
            if #unavailable(iOS 27) { sessionMoveActions(session, of: server) }
            Divider()
            Button("Close Session", systemImage: "xmark", role: .destructive) { server.askCloseSession(session) }
        }
        .disabled(!server.isConnected)
    }

    private func reorders(_ server: PhoneModel) -> Bool {
        server.isConnected && !searching && server.serverOffer.has("session_reorder")
    }

    @ViewBuilder private func sessionMoveActions(_ session: SessionInfo, of server: PhoneModel) -> some View {
        if reorders(server), let at = server.sessions.firstIndex(where: { $0.id == session.id }) {
            if at > 0 {
                Button("Move Up", systemImage: "arrow.up") { server.reorderSession(session.id, to: at - 1) }
            }
            if at < server.sessions.count - 1 {
                Button("Move Down", systemImage: "arrow.down") { server.reorderSession(session.id, to: at + 1) }
            }
        }
    }

    /// The session's spaces in its order, narrowed by the search: a space is found by its name, its session's, its
    /// machine's or a folder one of its panes is in.
    private func listed(_ session: SessionInfo, of server: PhoneModel, query: String) -> [SpaceInfo] {
        let spaces = session.spaces.compactMap { id in server.spaces.first { $0.id == id } }
        return spaces.filter { space in
            SpaceSearch.matches(query, [space.name, session.name, server.serverName] + space.paneDirs.values.map(SpaceSearch.folder))
        }
    }

    // MARK: Rows

    private func row(_ space: SpaceInfo, of server: PhoneModel) -> some View {
        let statuses = Array(space.paneStatuses.values)
        let needsYou = statuses.contains { if case .needsYou = $0 { true } else { false } }
        let working = statuses.contains { $0.rank == .working }
        let sounds = space.allPanes.contains { server.sounds($0.id) }
        return Button {
            Log.info("home: open \(space.id) on \(server.serverName)")
            servers.open(space: space.id, of: server)
        } label: {
            HStack(spacing: Racks.Space.gapLarge) {
                SpaceTile(space: space, needsYou: needsYou)
                if sounds { SoundMark() }
                Text(space.name).racksFont(.rowTitle)
                    .foregroundStyle(Racks.Tone.textPrimary.color)
                    .lineLimit(1)
                Spacer(minLength: 8)
                Image(systemName: "ellipsis").font(.system(size: 15, weight: .bold))
                    .foregroundStyle(Racks.Tone.textTertiary.color)
                    .opacity(working ? 1 : 0)
                    .accessibilityHidden(!working)
                    .accessibilityLabel("Working")
                Image(systemName: "chevron.right").font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(Racks.Tone.textTertiary.color)
            }
            .padding(.horizontal, Racks.Space.listSide)
            .frame(minHeight: Self.rowHeight)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("space \(space.name)")
        .accessibilityValue([needsYou ? "needs you" : working ? "working" : nil, sounds ? "playing sound" : nil].compactMap { $0 }.joined(separator: ", "))
        .modifier(HomeDragSource(id: space.id, enabled: server.isConnected && !searching, began: {
            began(.space(space.id), of: server)
        }, ended: endDrag))
        .contextMenu { spaceActions(space, of: server).disabled(!server.isConnected) }
    }

    private func askSessionName(for server: PhoneModel, holding space: String? = nil) {
        newSessionName = ""
        naming = NewSession(server: server, space: space)
    }

    // MARK: Dragging spaces and sessions

    private func began(_ item: HomeDragged.Item, of server: PhoneModel) {
        let now = HomeDragged(server: ObjectIdentifier(server), item: item)
        guard dragged != now else { return }
        dragged = now
        Log.info("home drag: \(now.space ?? now.session ?? "") on \(server.serverName)")
    }

    private func endDrag() {
        dragged = nil
        aimed = nil
        pointer = nil
    }

    /// The drag's moves for VoiceOver, which cannot drag a row.
    @ViewBuilder private func moveActions(_ space: SpaceInfo, in session: SessionInfo, of server: PhoneModel) -> some View {
        if server.isConnected, !searching, let at = session.spaces.firstIndex(of: space.id) {
            if at > 0 {
                Button("Move Up") { server.moveSpace(space.id, toSession: session.id, index: at - 1) }
            }
            if at < session.spaces.count - 1 {
                Button("Move Down") { server.moveSpace(space.id, toSession: session.id, index: at + 1) }
            }
            Button("Move to New Session") {
                askSessionName(for: server, holding: space.id)
            }
        }
    }

    private var insertionLine: some View {
        Capsule().fill(Racks.Tone.accent.color)
            .frame(height: 3)
            .padding(.horizontal, Racks.Space.listSide)
            .allowsHitTesting(false)
    }

    private func aims(_ server: PhoneModel, _ session: SessionInfo, _ place: HomeAim.Place) -> Bool {
        aimed == HomeAim(server: ObjectIdentifier(server), session: session.id, place: place)
    }

    private func aimsReorder(_ server: PhoneModel, _ session: SessionInfo) -> Bool {
        guard case .reorder = aimed?.place else { return false }
        return aimed?.server == ObjectIdentifier(server) && aimed?.session == session.id
    }

    /// `place` is where a dragged space lands; a dragged session takes this session's place wherever it is dropped in it.
    private func drop(on server: PhoneModel, _ session: SessionInfo, place: @escaping (CGPoint) -> HomeAim.Place) -> HomeDropTarget {
        HomeDropTarget(accepts: { dragged?.server == ObjectIdentifier(server) },
                       aim: { point in
                           var spot = place(point)
                           if let moving = dragged?.session {
                               let held = server.sessions.map(\.id)
                               // Over itself it stays: a drop at the end of its own place changes nothing.
                               spot = .reorder(HomeDrop.taking(session.id, moving: moving, in: held) ?? .before(moving))
                           }
                           return HomeAim(server: ObjectIdentifier(server), session: session.id, place: spot)
                       },
                       aimed: $aimed,
                       land: { land($0, on: server) })
    }

    private func land(_ aim: HomeAim, on server: PhoneModel) {
        if let moving = dragged?.session {
            dragged = nil
            guard case let .reorder(spot) = aim.place,
                  let index = spot.index(moving: moving, into: server.sessions.map(\.id)) else { return }
            server.reorderSession(moving, to: index)
            return
        }
        guard let space = dragged?.space else { return }
        dragged = nil
        if aim.place == .newSession {
            askSessionName(for: server, holding: space)
            return
        }
        guard let session = server.sessions.first(where: { $0.id == aim.session }) else { return }
        let spot: HomeDrop = if case let .row(spot) = aim.place { spot } else { .end }
        guard let index = spot.index(moving: space, into: session.spaces) else { return }
        server.moveSpace(space, toSession: session.id, index: index)
    }

    /// While a space is dragged it takes the bottom bar's place, in reach however far the list runs.
    private func newSessionTarget(_ server: PhoneModel) -> some View {
        let id = ObjectIdentifier(server)
        let here = HomeAim(server: id, session: "", place: .newSession)
        let on = aimed == here
        return Image(systemName: "plus.rectangle.on.rectangle").font(.system(size: 22, weight: .medium))
            .foregroundStyle(Racks.Tone.textPrimary.color)
            .frame(maxWidth: .infinity)
            .frame(height: Self.barButton)
            .background((on ? Racks.Tone.accent : Racks.Tone.surfaceBar).color, in: Capsule())
            .overlay { Capsule().strokeBorder(Racks.Tone.lineHairline.color, style: StrokeStyle(lineWidth: 1.5, dash: [6, 4])) }
            .contentShape(Capsule())
            .modifier(HomeDropSite(pointer: $pointer, delegate: HomeDropTarget(accepts: { dragged?.server == id }, aim: { _ in here },
                                                                            aimed: $aimed, land: { land($0, on: server) })))
            .modifier(bar)
            .accessibilityElement()
            .accessibilityLabel("New session")
            .accessibilityIdentifier("drop new session")
    }

    private func spaceActions(_ space: SpaceInfo, of server: PhoneModel) -> some View {
        SpaceItems(model: server, space: space, rename: { renaming = SpaceRename(server: server, space: space.id, name: space.name) }, separatesClose: true)
    }

    // MARK: Bottom bar

    private var searchField: some View {
        CapsuleField {
            TextField("Search", text: $search)
                .focused($searchFocused)
                .onAppear { searchFocused = true }
                .accessibilityIdentifier("home search field")
        }
    }

    private var bottomBar: some View {
        let waiting = servers.servers.contains { $0.needsYouCount > 0 }
        let finished = servers.servers.contains { $0.agentRows(scope: .all).contains { $0.rank == .done } }
        return HStack(spacing: Racks.Space.gapLarge) {
            barButton("gearshape", label: "Settings", id: "home settings") {
                settingsShown = SettingsOpening(route: nil)
            }
            Spacer()
            barButton(searching ? "xmark" : "magnifyingglass", label: searching ? "Close search" : "Search", id: "home search") {
                searching.toggle()
                if !searching { search = "" }
                Log.info("home: search \(searching ? "open" : "closed")")
            }
            barButton("bubble.left.and.bubble.right", label: "Agents", id: "home agents", on: agentMode) {
                withAnimation(.smooth(duration: 0.22)) { agentMode.toggle() }
                Log.info("home: \(agentMode ? "agents" : "panes"), \(waiting ? "something waits" : "nothing waits")")
            }
            .overlay(alignment: .topTrailing) {
                HStack(spacing: 3) {
                    if finished { Circle().fill(Color.green).frame(width: 10, height: 10) }
                    if waiting { Circle().fill(Racks.Tone.needsYou.color).frame(width: 10, height: 10) }
                }
                .offset(x: -4, y: 4)
                .accessibilityHidden(true)
            }
            .accessibilityValue([waiting ? "needs you" : nil, finished ? "done" : nil].compactMap { $0 }.joined(separator: ", "))
        }
        .modifier(bar)
    }

    /// Where the bottom bar's controls sit, over its fade.
    private var bar: some ViewModifier {
        BottomBar(height: Self.barHeight, fade: barFade)
    }

    /// The list fades into the page background above the buttons, which sit on that background.
    private var barFade: some View {
        let bg = Racks.Tone.bgList.color
        return VStack(spacing: 0) {
            LinearGradient(colors: [bg.opacity(0), bg], startPoint: .top, endPoint: .bottom)
                .frame(height: Self.barFade)
            bg
        }
        .padding(.top, -Self.barFade)
        .ignoresSafeArea(edges: .bottom)
        .allowsHitTesting(false)
    }

    private func barButton(_ symbol: String, label: String, id: String, on: Bool = false, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol).font(.system(size: 20, weight: .medium))
                .foregroundStyle(Racks.Tone.textPrimary.color)
                .frame(width: Self.barButton, height: Self.barButton)
                .background((on ? Racks.Tone.accent : Racks.Tone.surfaceBar).color, in: Circle())
                .overlay { Circle().strokeBorder(Racks.Tone.lineHairline.color, lineWidth: 1) }
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityIdentifier(id)
    }

    private static let rowHeight = Racks.Space.homeRow + 10
    private static let barButton: CGFloat = 56
    private static let barHeight: CGFloat = 72
    private static let barFade: CGFloat = 72

    private func connectionText(_ server: PhoneModel) -> String {
        if server.restarting, !server.isConnected { return "Restarting…" }
        return switch server.connection {
        case .connecting: "Connecting…"
        case .connected: ""
        case .unreachable: "Unreachable"
        }
    }

    /// What home lists, for phone.log: each server's sessions with their space counts.
    private var shownSummary: String {
        servers.servers.map { server in
            "\(server.serverName)[\(server.sessions.map { "\($0.name):\($0.spaces.count)" }.joined(separator: ","))]"
        }.joined(separator: " ")
    }

    /// Checks drive home through launch environment: `WHEEL_SHOW_SESSION=<server>/<session>` shows that server's session
    /// by names, `WHEEL_START_SPACE=<name>` opens that space from home as a row's tap does, `WHEEL_HOME_AGENTS=1`
    /// opens the agents sheet, `WHEEL_SETTINGS=1` opens the gear's Settings and
    /// `WHEEL_SETTINGS=machine:<name>` that machine's row in it, `WHEEL_MACHINE=<name>` opens that machine's ⋯ › Settings,
    /// `WHEEL_RENAME=<name>:<new name>` saves a new name as the Name screen's Save does, and `WHEEL_MOVE_SERVER=<from>,<to>`
    /// moves a server as a drag in the gear's machine list does (`to` as `onMove` gives it).
    /// Until every paired server is connected, or 30 seconds.
    private func waitForServers() async {
        for _ in 0 ..< 30 where servers.servers.contains(where: { !$0.isConnected }) {
            try? await Task.sleep(for: .seconds(1))
        }
    }

    private func driveFromEnvironment() async {
        #if DEBUG
        let env = ProcessInfo.processInfo.environment
        if let spec = env["WHEEL_SHOW_SESSION"], let slash = spec.firstIndex(of: "/") {
            let (serverName, sessionName) = (String(spec[..<slash]), String(spec[spec.index(after: slash)...]))
            for _ in 0 ..< 30 where !servers.servers.contains(where: { $0.serverName == serverName && $0.sessions.contains { $0.name == sessionName } }) {
                try? await Task.sleep(for: .seconds(1))
            }
            if let server = servers.servers.first(where: { $0.serverName == serverName }), let session = server.sessions.first(where: { $0.name == sessionName }) {
                Log.info("home: show session \(serverName)/\(sessionName)")
                servers.show(session: session.id, of: server)
            } else {
                Log.info("home: no session \(spec)")
            }
        }
        if let name = env["WHEEL_START_SPACE"] {
            for _ in 0 ..< 30 where !servers.servers.contains(where: { $0.spaces.contains { $0.name == name } }) {
                try? await Task.sleep(for: .seconds(1))
            }
            if let server = servers.servers.first(where: { $0.spaces.contains { $0.name == name } }),
               let space = server.spaces.first(where: { $0.name == name }) {
                Log.info("home: start space \(name)")
                servers.open(space: space.id, of: server)
            }
        }
        if env["WHEEL_HOME_AGENTS"] == "1" { agentMode = true }
        if let spec = env["WHEEL_MOVE_SERVER"]?.split(separator: ",").compactMap({ Int($0) }), spec.count == 2 {
            await waitForServers()
            servers.move(fromOffsets: IndexSet(integer: spec[0]), toOffset: spec[1])
        }
        if let spec = env["WHEEL_SETTINGS"] {
            await waitForServers()
            let name = spec.hasPrefix("machine:") ? String(spec.dropFirst("machine:".count)) : nil
            let machine = name.flatMap { name in servers.servers.first { $0.serverName == name } }
            Log.info("home: open settings\(machine.map { " on machine \($0.serverName)" } ?? "")")
            settingsShown = SettingsOpening(route: machine.map { .machine($0) })
        }
        if let name = env["WHEEL_MACHINE"] {
            await waitForServers()
            machineOpen = servers.servers.first { $0.serverName == name }
            Log.info("home: \(name) ⋯ › Settings\(machineOpen == nil ? ": no such machine" : "")")
        }
        if let spec = env["WHEEL_RENAME"], let colon = spec.firstIndex(of: ":") {
            await waitForServers()
            let (name, new) = (String(spec[..<colon]), String(spec[spec.index(after: colon)...]))
            if let server = servers.servers.first(where: { $0.serverName == name }) {
                Log.info("home: rename \(name) to \(new)")
                server.setSetting(SettingField(layer: .global, key: "server.name"), to: new)
            }
        }
        #endif
    }
}

/// A space's tile on home: its focused pane's logo or symbol on a 34 pt rounded square, a second square peeking above
/// it when the space holds more than one pane, and an orange dot at the top right while an agent needs the person.
private struct SpaceTile: View {
    let space: SpaceInfo
    let needsYou: Bool

    var body: some View {
        let panes = space.allPanes
        let focused = panes.first { $0.id == space.focus } ?? panes.first
        ZStack(alignment: .topTrailing) {
            if panes.count > 1 {
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .fill(Racks.Tone.textTertiary.color.opacity(0.55))
                    .frame(width: Racks.Space.tile - 6, height: Racks.Space.tile)
                    .offset(x: -3, y: -5)
            }
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .fill(Racks.Tone.surfaceRaised.color)
                .overlay { PaneTile(focused?.kind ?? .empty).image(size: Racks.Space.tile - 12) }
                .frame(width: Racks.Space.tile, height: Racks.Space.tile)
            Circle().fill(Racks.Tone.needsYou.color)
                .overlay { Circle().strokeBorder(Racks.Tone.surfaceCard.color, lineWidth: 1.5) }
                .frame(width: 11, height: 11)
                .offset(x: 3, y: -3)
                .opacity(needsYou ? 1 : 0)
        }
        .frame(width: Racks.Space.tile, height: Racks.Space.tile)
        .accessibilityHidden(true)
    }
}

/// A search-style field: a magnifying glass and a text field, typed as written, in a capsule.
struct CapsuleField<Field: View>: View {
    @ViewBuilder let field: Field

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass").foregroundStyle(Racks.Tone.textSecondary.color)
            field
                .autocorrectionDisabled()
                .textInputAutocapitalization(.never)
        }
        .padding(.horizontal, 12)
        .frame(height: 40)
        .background(Racks.Tone.surfaceCard.color, in: Capsule())
        .padding(.top, 8)
    }
}


/// A request whose sheet is open on home.
private struct RequestShown: Identifiable {
    let model: PhoneModel
    let perm: PermInfo
    var id: String { perm.id }
}

/// A session being renamed on home.
private struct SessionRename {
    let server: PhoneModel
    let session: String
    var name: String
}

/// The session being named, and the dragged space it will hold.
private struct NewSession {
    let server: PhoneModel
    let space: String?
}

private struct BottomBar<Fade: View>: ViewModifier {
    let height: CGFloat
    let fade: Fade

    func body(content: Content) -> some View {
        content
            .padding(.horizontal, Racks.Space.listSide + 4)
            .padding(.bottom, 8)
            .frame(height: height, alignment: .bottom)
            .background { fade }
    }
}
