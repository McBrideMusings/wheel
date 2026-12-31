import SwiftUI
import WheelKit
import WheelUI

/// The panes button's overview, in place of the page: one page per space of the shown session, swiped sideways, each
/// its panes list; a dot per space at the foot, orange for one that waits on the person. The lit button closes it.
struct Overview: View {
    let model: PhoneModel
    /// The pane on screen under the overview, which is one of the active space's.
    let shown: String?
    let openView: (ViewInfo, _ space: String) -> Void
    /// Makes a pane beside the given one.
    let newPane: (_ beside: String, PhoneModel.NewPane) -> Void
    /// Closes the overview, with the space the person was looking at; a row's tap has already focused its pane.
    let close: (_ on: String?) -> Void
    /// The space whose page is on screen.
    @State private var page: String?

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
            dots
                // The list's background runs on under the dots; the header keeps every page header's.
                .background(Color(.systemBackground).ignoresSafeArea(edges: .bottom))
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("panes list")
        .onAppear { page = model.activeSpace?.id }
        .onChange(of: model.shownSession?.id) { _, _ in page = model.activeSpace?.id }
        .onChange(of: space?.id) { _, _ in Log.info("overview: space \(space?.name ?? "none")") }
    }

    private var header: some View {
        HStack(spacing: Racks.Space.gapSmall) {
            PageName(title: space?.name ?? "",
                     subtitle: [model.shownSession?.name, model.serverName].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · "),
                     kind: nil)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("overview title")
            HStack(spacing: 0) {
                newPaneMenu
                Button {
                    Log.info("overview: close on \(space?.name ?? "none")")
                    close(space?.id)
                } label: {
                    HeaderPillIcon(symbol: "square.on.square")
                        .background(Racks.Tone.surfaceSelected.color, in: Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Close panes")
                .accessibilityAddTraits(.isSelected)
                .accessibilityIdentifier("overview close")
            }
            .padding(.leading, Racks.Chat.headerPillLeading).padding(.trailing, Racks.Chat.headerPillTrailing)
            .frame(height: Racks.Chat.headerControl)
            .racksControl(Capsule())
        }
        .padding(.horizontal, Racks.Chat.headerSide)
        .padding(.bottom, Racks.Chat.headerFoot)
        .overlay(alignment: .bottom) { Racks.Tone.lineSeparator.color.frame(height: Racks.Chat.hairline) }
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
            HeaderPillIcon(symbol: "plus")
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
