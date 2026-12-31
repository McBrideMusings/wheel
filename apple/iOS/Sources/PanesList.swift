import SwiftUI
import WheelKit
import WheelUI

/// One space's page of the overview: NEEDS YOU, a permission card per asker with a waiting request, backgrounded or
/// not; PANES, its pages in order; then AGENTS, the other agents on those pages, most in need first. A row, a tile or a
/// card's title opens its pane and closes the overview. Backgrounded panes are in the overview's tray.
struct PanesList: View {
    let model: PhoneModel
    let space: SpaceInfo
    /// The pane on screen under the overview, when this is its space.
    let shown: String?
    /// Opens a pane from a row or a card's title.
    let open: (String) -> Void
    /// Closes the list once a tile has opened its pane.
    let done: () -> Void
    @State private var requestShown: PermInfo?
    @State private var height: CGFloat = 0

    var body: some View {
        let rows = model.agentRows(scope: .space(space.id))
        let requests = requests(rows)
        let listed = rows.filter { row in !row.backgrounded && !requests.contains { $0.perm.agent == row.agent } }
        let panes = space.onScreenPanes
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if !requests.isEmpty {
                    header("Needs you")
                    VStack(spacing: 10) {
                        ForEach(requests, id: \.perm.id) { card($0.perm, count: $0.count, pane: $0.pane) }
                    }
                    .padding(.bottom, 14)
                }
                header("Panes")
                PaneRows(model: model, space: space, panes: panes, shown: shown, open: open)
                if rows.isEmpty || !listed.isEmpty {
                    header("Agents").padding(.top, 14)
                    VStack(spacing: 10) {
                        if rows.isEmpty {
                            Text("No agents in this space")
                                .font(.subheadline).foregroundStyle(.secondary)
                                .frame(maxWidth: .infinity).padding(.vertical, 16)
                                .accessibilityIdentifier("no agents")
                        }
                        AgentTiles(model: model, rows: listed, done: done)
                    }
                }
            }
            // The foot clears the tray button and the +.
            .padding(.horizontal, 16).padding(.bottom, 80)
        }
        .background(Color(.systemBackground))
        .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { height = $0 }
        .requestSheet($requestShown, model: model)
        .onAppear {
            Log.info("panes list: \(space.name): panes [\(panes.map(\.id).joined(separator: ", "))], agents \(rows.map { "\($0.agent)=\($0.rank.title)\($0.backgrounded ? "(bg)" : "")" }.joined(separator: ", "))")
        }
        .onChange(of: requests.map(\.perm.id), initial: true) { _, ids in
            Log.info("panes list: \(space.name): needs you [\(ids.joined(separator: ", "))]")
        }
    }

    /// One entry per asker of this space, its oldest request first: an agent by name, a web pane's command by pane id.
    private func requests(_ rows: [AgentRow]) -> [(perm: PermInfo, count: Int, pane: String)] {
        let askers = rows.map { (id: $0.agent, pane: $0.pane) } + space.ownedPanes.map { (id: $0.id, pane: $0.id) }
        return askers.compactMap { asker in
            let waiting = model.perms.filter { $0.agent == asker.id }
            return waiting.first.map { (perm: $0, count: waiting.count, pane: asker.pane) }
        }
    }

    /// The chat's own request card, headed by who asks.
    private func card(_ perm: PermInfo, count: Int, pane: String) -> some View {
        let name = model.askerName(perm.agent)
        return PermissionCard(perm: perm, count: count, answer: model.answer, mcp: perm.mcpCard(machine: model.serverName), logo: model.mcpLogo,
                              name: name,
                              cap: height * AgentPane.requestShare, open: { open(pane) }) { requestShown = perm }
            .environment(\.colorScheme, .dark)
    }

    private func header(_ title: String) -> some View {
        SectionTitle(title).padding(.top, 8)
    }
}

/// The small grey capitals over a list's group.
private struct SectionTitle: View {
    let title: String
    init(_ title: String) { self.title = title }

    var body: some View {
        Text(title.uppercased())
            .font(.footnote).foregroundStyle(.secondary)
            .padding(.horizontal, 16).padding(.bottom, 6)
    }
}

/// The overview's tray: the space's backgrounded panes of every kind, as rows.
struct BackgroundedSheet: View {
    let model: PhoneModel
    let space: SpaceInfo
    let open: (String) -> Void

    var body: some View {
        let panes = space.backgroundedPanes
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                SectionTitle("Backgrounded")
                if panes.isEmpty {
                    Text("No backgrounded panes").font(.subheadline).foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity).padding(.vertical, 16)
                } else {
                    PaneRows(model: model, space: space, panes: panes, shown: nil, open: open)
                }
            }
            .padding(.horizontal, 16).padding(.top, 24).padding(.bottom, 16)
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("backgrounded sheet")
    }
}

/// Pane rows in one grouped card.
private struct PaneRows: View {
    let model: PhoneModel
    let space: SpaceInfo
    let panes: [(id: String, kind: PaneKind)]
    /// The pane that carries the check.
    let shown: String?
    let open: (String) -> Void

    var body: some View {
        VStack(spacing: 0) {
            ForEach(Array(panes.enumerated()), id: \.element.id) { i, pane in
                if i > 0 { Divider().padding(.leading, 52) }
                PaneRow(model: model, space: space, pane: pane, shown: pane.id == shown) { open(pane.id) }
            }
        }
        .background(Color(.secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
}

/// A pane's row: its tile, name and detail, a check on the one shown and an orange dot on a waiting one.
private struct PaneRow: View {
    let model: PhoneModel
    let space: SpaceInfo
    let pane: (id: String, kind: PaneKind)
    let shown: Bool
    let open: () -> Void

    var body: some View {
        let status = model.paneStatus(pane.id)
        let waiting = if case .needsYou = status { true } else { false }
        let sounds = model.sounds(pane.id)
        Button(action: open) {
            HStack(spacing: 12) {
                PaneIcon(kind: pane.kind)
                if sounds { SoundMark() }
                VStack(alignment: .leading, spacing: 2) {
                    Text(model.pageName(pane.id, in: space)).font(.body).foregroundStyle(.primary).lineLimit(1)
                    Text(detail(status)).font(.footnote).foregroundStyle(.secondary)
                        .lineLimit(1).truncationMode(.middle)
                }
                Spacer(minLength: 8)
                Circle().fill(Color.orange).frame(width: 8, height: 8).opacity(waiting ? 1 : 0)
                Image(systemName: "checkmark").font(.body.weight(.semibold)).foregroundStyle(.tint)
                    .opacity(shown ? 1 : 0)
            }
            .padding(.horizontal, 16).padding(.vertical, 10)
            .frame(minHeight: 56)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("pane row \(pane.id)")
        .accessibilityValue([shown ? "shown" : nil, waiting ? "needs you" : nil, sounds ? "playing sound" : nil].compactMap { $0 }.joined(separator: ", "))
    }

    /// The line under a pane's name: a browser's page, an agent's state, an artifact's scope, a shell's kind.
    private func detail(_ status: PaneStatus?) -> String {
        switch pane.kind {
        case let .browser(url): model.browsers[model.mirror(pane.id)?.source ?? pane.id]?.address ?? url
        case .agent, .terminal(_, _?): status.map(PhoneCommands.stateWords) ?? "idle"
        case .terminal: "shell"
        case let .web(artifact): "\(artifact.scope.rawValue) artifact"
        case .empty: "empty"
        case let .unknown(kind, _): kind
        }
    }
}
