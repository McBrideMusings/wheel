import SwiftUI
import WheelKit
import WheelUI

/// The panes button's overview, a state of the page: one page per space of the shown session, swiped sideways, each its
/// panes list; a dot per space at the foot, orange for one that waits on the person. The panes button stays where it
/// was, lit, and a tap closes it. The backgrounded tray and the + float over the list's foot.
struct Overview: View {
    let model: PhoneModel
    /// The pane on screen under the overview, which is one of the active space's.
    let shown: String?
    let openView: (ViewInfo, _ space: String) -> Void
    /// Makes a pane beside the given one.
    let newPane: (_ beside: String, PhoneModel.NewPane) -> Void
    /// Closes the overview, with the space the person was looking at; a row's tap has already focused its pane.
    let close: (_ on: String?) -> Void
    /// The header's ✕.
    let goHome: () -> Void
    /// The space whose page is on screen.
    @State private var page: String?
    @State private var trayOpen = false
    @State private var renaming: SpaceRename?

    private var spaces: [SpaceInfo] {
        (model.shownSession?.spaces ?? []).compactMap { id in model.spaces.first { $0.id == id } }
    }
    /// The space on screen: the swiped-to one while the session still holds it, else the active one.
    private var space: SpaceInfo? { spaces.first { $0.id == page } ?? model.activeSpace }

    var body: some View {
        VStack(spacing: 0) {
            header
            TabView(selection: $page) {
                ForEach(spaces) { space in
                    VStack(spacing: 0) {
                        ViewStrip(views: model.views[space.id] ?? [], shown: nil) { openView($0, space.id) }
                        PanesList(model: model, space: space, shown: space.id == model.activeSpace?.id ? shown : nil) { id in
                            Log.info("panes list: open \(id)")
                            model.focus(space: space.id, pane: id)
                            close(nil)
                        } done: {
                            close(nil)
                        }
                    }
                    .accessibilityElement(children: .contain)
                    .accessibilityIdentifier("panes page \(space.name)")
                    .tag(Optional(space.id))
                }
            }
            .tabViewStyle(.page(indexDisplayMode: .never))
            .overlay(alignment: .bottom) {
                HStack {
                    trayButton
                    Spacer()
                    newPaneMenu
                }
                .padding(.horizontal, 16).padding(.bottom, 4)
            }
            dots
                // The list's background runs on under the dots; the header keeps every page header's.
                .background(Color(.systemBackground).ignoresSafeArea(edges: .bottom))
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("panes list")
        .onAppear { page = model.activeSpace?.id }
        .onChange(of: model.shownSession?.id) { _, _ in page = model.activeSpace?.id }
        .onChange(of: space?.id) { _, _ in Log.info("overview: space \(space?.name ?? "none")") }
        .modifier(SpaceDialogs(renaming: $renaming))
        .sheet(isPresented: $trayOpen) {
            if let space {
                BackgroundedSheet(model: model, space: space) { id in
                    Log.info("backgrounded tray: open \(id)")
                    trayOpen = false
                    model.focus(space: space.id, pane: id)
                    close(nil)
                }
            }
        }
    }

    /// The pane on screen under the overview, a backgrounded one included, else the one it last focused.
    private var front: (id: String, kind: PaneKind)? {
        let panes = (space?.onScreenPanes ?? []) + (space?.backgroundedPanes ?? [])
        let id = space.flatMap { $0.id == model.activeSpace?.id ? shown ?? $0.focus : $0.focus }
        return panes.first { $0.id == id } ?? panes.first
    }

    private var header: some View {
        PageHeader(title: space?.name ?? "",
                   subtitle: [model.shownSession?.name, model.serverName].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · "),
                   back: goHome, closes: true) {
            StackPill(stack: model.paneStack(space, shown: front, on: true) {
                Log.info("overview: close on \(space?.name ?? "none")")
                close(space?.id)
            }) {
                Menu {
                    if let space {
                        SpaceItems(model: model, space: space,
                                   rename: { renaming = SpaceRename(server: model, space: space.id, name: space.name) },
                                   separatesClose: true, offersNewPane: false)
                    }
                } label: {
                    HeaderPillIcon(symbol: "ellipsis")
                }
                .disabled(!model.isConnected)
                .accessibilityLabel("Space menu")
                .accessibilityIdentifier("space menu")
            }
        }
    }

    /// The backgrounded panes of the space on screen, hidden until asked for.
    private var trayButton: some View {
        let tray = space?.backgroundedPanes ?? []
        let waiting = model.anyNeedsYou(tray)
        return Button {
            Log.info("overview: tray open \(space?.name ?? "none") \(tray.count)")
            trayOpen = true
        } label: {
            HStack(spacing: 8) {
                Image(systemName: "tray.full")
                if !tray.isEmpty { Text("\(tray.count)") }
                if tray.contains(where: { model.sounds($0.id) }) { SoundMark() }
            }
            .font(.body.weight(.semibold)).foregroundStyle(Racks.Tone.textPrimary.color)
            .padding(.horizontal, 18).frame(height: Racks.Chat.headerControl)
            .racksControl(Capsule())
            .contentShape(Capsule())
            .overlay(alignment: .topTrailing) {
                if waiting { Circle().fill(Racks.Tone.needsYou.color).frame(width: 7, height: 7).padding(.top, 7).padding(.trailing, 11) }
            }
        }
        .buttonStyle(.plain)
        .disabled(tray.isEmpty)
        .accessibilityLabel("Backgrounded panes")
        .accessibilityValue(waiting ? "\(tray.count), one needs you" : "\(tray.count)")
        .accessibilityIdentifier("backgrounded tray")
    }

    /// The +: a pane of the chosen kind beside the space's shown pane, else its focus.
    private var newPaneMenu: some View {
        let beside = space.flatMap { $0.id == model.activeSpace?.id ? shown ?? $0.focus : $0.focus }
        let make = { (kind: PhoneModel.NewPane) in
            if let beside { newPane(beside, kind) }
        }
        return Menu {
            ForEach(AgentInfo.pickable(model.agents), id: \.name) { agent in
                Button { make(.agent(agent.name)) } label: { PaneTile.agent(agent.name).label(agent.name.capitalized) }
            }
            Button { make(.terminal) } label: { PaneTile.terminal.label("Terminal") }
                .accessibilityIdentifier("new pane terminal")
            Button { make(.browser) } label: { PaneTile.browser.label("Browser") }
                .accessibilityIdentifier("new pane browser")
            Button { make(.empty) } label: { PaneTile(.empty).label("Empty") }
                .accessibilityIdentifier("new pane empty")
        } label: {
            Image(systemName: "plus").font(.title2.weight(.semibold)).foregroundStyle(Racks.Tone.textPrimary.color)
                .frame(width: 56, height: 56)
                .racksControl(Circle())
                .contentShape(Circle())
        }
        .disabled(!model.isConnected || beside == nil)
        .accessibilityLabel("New pane")
        .accessibilityIdentifier("new pane")
    }

    private var dots: some View {
        let waiting = spaces.filter { PhoneModel.needsYou(in: [$0]) > 0 }
        let ids = spaces.map(\.id)
        let index = space.flatMap { ids.firstIndex(of: $0.id) } ?? 0
        return HStack(spacing: 8) {
            ForEach(spaces) { each in
                let needs = waiting.contains { $0.id == each.id }
                Circle()
                    .fill(needs ? Racks.Tone.needsYou.color : Racks.Tone.textPrimary.color)
                    .opacity(each.id == space?.id ? 1 : needs ? 0.7 : 0.25)
                    .frame(width: 7, height: 7)
            }
        }
        .frame(maxWidth: .infinity, minHeight: 28)
        .accessibilityElement()
        .accessibilityLabel("Spaces")
        .accessibilityValue((["\(index + 1) of \(ids.count)"] + waiting.map { "\($0.name) needs you" }).joined(separator: ", "))
        .accessibilityIdentifier("overview dots")
        .accessibilityAdjustableAction { direction in
            let next = index + (direction == .increment ? 1 : -1)
            if ids.indices.contains(next) { withAnimation { page = ids[next] } }
        }
    }
}
