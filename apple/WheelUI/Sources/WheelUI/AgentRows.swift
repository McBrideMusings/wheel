import SwiftUI
import WheelKit

/// What an ```agents line's pane is doing now, which picks its row's icon.
public enum AgentRowState: Sendable {
    case wantsToRun, asks, working, failed, idle
}

/// How a chat reads an ```agents line's pane: its live state, and a way to open it. The app holds both, so it supplies
/// them through the environment; with none, a row has a neutral icon and no chevron.
public struct ChatAgentRows: Sendable {
    public var state: @MainActor @Sendable (_ pane: String) -> AgentRowState?
    public var open: @MainActor @Sendable (_ pane: String) -> Void

    public init(state: @escaping @MainActor @Sendable (String) -> AgentRowState?,
                open: @escaping @MainActor @Sendable (String) -> Void) {
        self.state = state
        self.open = open
    }

    public static let none = ChatAgentRows(state: { _ in nil }, open: { _ in })
}

private struct ChatAgentRowsKey: EnvironmentKey {
    static let defaultValue = ChatAgentRows.none
}

extension EnvironmentValues {
    public var chatAgentRows: ChatAgentRows {
        get { self[ChatAgentRowsKey.self] }
        set { self[ChatAgentRowsKey.self] = newValue }
    }
}

/// An ```agents fence drawn as faded tool rows (HANDOFF.md R14): an icon for what the pane is doing, the line's text and
/// a chevron that opens the pane. No dot and no colour: the icon alone says the state.
struct AgentRowsView: View {
    @Environment(\.chatAppearance) private var look
    @Environment(\.chatAgentRows) private var rows
    let lines: [AgentsFence.Line]

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                let state = line.pane.isEmpty ? nil : rows.state(line.pane)
                Button { rows.open(line.pane) } label: {
                    HStack(spacing: ToolRowMetrics.gap) {
                        Image(systemName: Self.symbol(state))
                            .font(look.meta)
                            .frame(width: ToolRowMetrics.icon)
                        Text(line.text)
                            .font(look.line)
                            .lineLimit(1)
                            .truncationMode(.tail)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        if state != nil { Chevron(open: false) }
                    }
                    .foregroundStyle(.secondary)
                    .frame(minHeight: ToolRowMetrics.height)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(state == nil)
                .accessibilityIdentifier("agent row \(line.pane)")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    static func symbol(_ state: AgentRowState?) -> String {
        switch state {
        case .wantsToRun: "apple.terminal"
        case .asks: "questionmark.bubble"
        case .working: "arrow.clockwise"
        case .failed: "exclamationmark.triangle"
        case .idle: "checkmark"
        case nil: "circle.dashed"
        }
    }
}
