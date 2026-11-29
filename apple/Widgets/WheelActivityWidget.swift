import ActivityKit
import AppIntents
import SwiftUI
import WidgetKit

@main
struct WheelWidgets: WidgetBundle {
    var body: some Widget {
        WheelActivityWidget()
    }
}

/// A session's Live Activity on the Lock Screen and in the Dynamic Island: each agent working or
/// waiting, and the permission request waiting first, with Deny and Allow.
struct WheelActivityWidget: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: WheelActivityAttributes.self) { context in
            LockScreenActivity(attributes: context.attributes, state: context.state)
                .padding(16)
                .activitySystemActionForegroundColor(.primary)
        } dynamicIsland: { context in
            let state = context.state
            return DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    Label(state.name, systemImage: "circle.grid.2x2")
                        .font(.headline)
                        .lineLimit(1)
                }
                DynamicIslandExpandedRegion(.trailing) {
                    AgentCount(state: state)
                }
                DynamicIslandExpandedRegion(.bottom) {
                    if let ask = state.permission {
                        PermissionBlock(server: context.attributes.server, ask: ask)
                    } else {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(state.agents.prefix(3), id: \.pane) { AgentRow(agent: $0) }
                        }
                    }
                }
            } compactLeading: {
                AgentLogo(harness: state.agents.first?.harness)
            } compactTrailing: {
                AgentCount(state: state)
            } minimal: {
                AgentCount(state: state)
            }
            .keylineTint(state.permission == nil ? nil : .orange)
        }
    }
}

struct LockScreenActivity: View {
    let attributes: WheelActivityAttributes
    let state: WheelActivityAttributes.ContentState

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(state.name).font(.headline).lineLimit(1)
                Spacer()
                AgentCount(state: state)
            }
            ForEach(state.agents.prefix(4), id: \.pane) { AgentRow(agent: $0) }
            if state.agents.count > 4 {
                Text("\(state.agents.count - 4) more").font(.caption).foregroundStyle(.secondary)
            }
            if let ask = state.permission {
                PermissionBlock(server: attributes.server, ask: ask)
            }
        }
    }
}

/// "2 agents", with the number in tabular figures so the count never shifts what follows it.
struct AgentCount: View {
    let state: WheelActivityAttributes.ContentState

    var body: some View {
        Text("\(state.agents.count)")
            .monospacedDigit()
            .font(.headline)
            .foregroundStyle(state.permission == nil ? Color.secondary : Color.orange)
            .accessibilityLabel("\(state.agents.count) \(state.agents.count == 1 ? "agent" : "agents")")
    }
}

struct AgentRow: View {
    let agent: WheelActivityAttributes.Agent

    var body: some View {
        HStack(spacing: 8) {
            AgentLogo(harness: agent.harness)
            VStack(alignment: .leading, spacing: 0) {
                Text(agent.name).font(.subheadline).lineLimit(1)
                Text(agent.space).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer()
            Text(agent.waiting ? "Needs you" : "Working")
                .font(.caption)
                .foregroundStyle(agent.waiting ? Color.orange : Color.secondary)
        }
    }
}

/// The agent's grey template logo; a terminal gets the terminal symbol.
struct AgentLogo: View {
    let harness: String?

    var body: some View {
        Group {
            if let harness, UIImage(named: "AgentLogo-\(harness)") != nil {
                Image("AgentLogo-\(harness)").renderingMode(.template).resizable().scaledToFit()
            } else {
                Image(systemName: "terminal").resizable().scaledToFit()
            }
        }
        .foregroundStyle(.secondary)
        .frame(width: 18, height: 18)
    }
}

/// The request's words and, when they answer it, Deny and Allow; a question opens the app.
struct PermissionBlock: View {
    let server: String
    let ask: WheelActivityAttributes.Permission

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(ask.space).font(.caption).foregroundStyle(.secondary)
            Text(ask.title).font(.subheadline).lineLimit(2)
            if ask.answerable {
                HStack(spacing: 8) {
                    Button(intent: AnswerPermissionIntent(server: server, request: ask.id, allow: false)) {
                        Text("Deny").frame(maxWidth: .infinity)
                    }
                    .tint(.red)
                    Button(intent: AnswerPermissionIntent(server: server, request: ask.id, allow: true)) {
                        Text("Allow").frame(maxWidth: .infinity)
                    }
                    .tint(.green)
                }
                .buttonStyle(.borderedProminent)
            } else {
                Text("Open Wheel to answer").font(.caption).foregroundStyle(.secondary)
            }
        }
    }
}
