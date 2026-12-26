import SwiftUI
import WheelKit
import WheelUI

/// The composer's model pill (HANDOFF.md §4.6): the model's name and its effort in grey, opening the agent's settings
/// sheet.
struct ModelButton: View {
    @Environment(\.composerControlHidden) private var concealed
    let model: PhoneModel
    let pane: String
    @ObservedObject var chat: AgentChat
    @State private var open = false

    var body: some View {
        let name = Self.shortName(of: chat.config)
        let effort = Self.effort(of: chat.config)
        // Gone from the tree while the composer is closed; what it presents hangs on the stack, which stays.
        ZStack {
            if !concealed {
                Button {
                    Log.info("model pill: open settings for \(pane)")
                    model.requestPaneInfo(pane)
                    open = true
                } label: {
                    HStack(spacing: Racks.Chat.modelPillGap) {
                        Text(name ?? "Settings").foregroundStyle(Racks.Tone.textPrimary.color)
                        // The effort gives way first on a narrow row; the pill never pushes the mic or the action button off.
                        if let effort { Text(effort).foregroundStyle(Racks.Tone.textSecondary.color).layoutPriority(-1) }
                    }
                    .font(.system(size: Racks.TypeRole.sectionHeader.size))
                    .lineLimit(1)
                    .padding(.horizontal, Racks.Chat.modelPillSide)
                    .frame(height: Racks.Chat.composerButton)
                    .background(Racks.Tone.surfaceRaised.color, in: Capsule())
                    .frame(height: Racks.Space.hitTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Model")
                .accessibilityIdentifier("model menu")
                .accessibilityValue([name, effort].compactMap { $0 }.joined(separator: ", "))
            }
        }
        .onChange(of: open) { _, now in Log.info("model pill: settings sheet \(now ? "shown" : "closed")") }
        .sheet(isPresented: $open) {
            AgentSettingsSheet(chat: chat, info: model.paneInfo[pane]) { model.setConfig(chat, $0, to: $1) }
                .presentationDetents([.medium, .large])
                .presentationDragIndicator(.visible)
        }
    }

    /// The effort the agent runs at ("High"), from its `thought_level` option.
    static func effort(of config: [ConfigOption]) -> String? {
        guard let option = config.first(where: { $0.category == "thought_level" }), case let .select(current, choices) = option.kind
        else { return nil }
        return choices.first { $0.value == current }?.name ?? current
    }

    /// The current model's name up to any parenthesis: "Sonnet 5.5 (1M context)" is "Sonnet 5.5".
    static func shortName(of config: [ConfigOption]) -> String? {
        guard let option = config.first(where: { $0.category == "model" }), case let .select(current, choices) = option.kind
        else { return nil }
        let name = choices.first { $0.value == current }?.name ?? current
        return name.components(separatedBy: " (").first ?? name
    }
}

/// Every setting the agent's harness offers, in the order it lists them, then the pane's info below a gap; scrolls
/// at half height and opens to full height.
private struct AgentSettingsSheet: View {
    @ObservedObject var chat: AgentChat
    let info: [InfoField]?
    let set: (ConfigOption, String) -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        Form {
            if !chat.config.isEmpty {
                // An option the agent takes only at a turn's start is disabled while one runs; the server refuses it then.
                let locked = chat.config.filter { $0.nextTurn && chat.isBusy }
                Section {
                    ForEach(chat.config) { option in row(option).disabled(option.nextTurn && chat.isBusy) }
                } footer: {
                    if !locked.isEmpty {
                        Text("\(locked.map(\.name).joined(separator: ", ")) can be changed when the turn ends. The agent takes it only at the start of a turn.")
                    }
                }
            }
            Section {
                PaneInfoView(fields: info)
            }
        }
        .safeAreaInset(edge: .bottom) {
            Button { dismiss() } label: {
                Text("Done").font(.headline).foregroundStyle(.white).frame(maxWidth: .infinity, minHeight: 44)
            }
            .buttonStyle(.borderedProminent)
            .buttonBorderShape(.capsule)
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .background(.bar)
            .accessibilityIdentifier("settings done")
        }
    }

    /// The control the harness asked for. A pick shows what the agent took when its new list arrives, not what was tapped.
    @ViewBuilder private func row(_ option: ConfigOption) -> some View {
        switch option.kind {
        case let .select(current, choices) where choices.contains(where: { $0.value == current }):
            Picker(option.name, selection: Binding(get: { current }, set: { set(option, $0) })) {
                ForEach(choices) { Text($0.isDefault == true ? "\($0.name) · Default" : $0.name).tag($0.value) }
            }
            .pickerStyle(.menu)
            .accessibilityIdentifier(option.category == "model" ? "model picker" : "config \(option.id)")
        case let .select(current, choices):
            // No choices, or a current value the list lacks: show it rather than a picker selecting nothing.
            LabeledContent(option.name, value: choices.first { $0.value == current }?.name ?? current)
        case let .boolean(current):
            Toggle(option.name, isOn: Binding(get: { current }, set: { set(option, $0 ? "true" : "false") }))
                .accessibilityIdentifier("config \(option.id)")
        case .unknown:
            LabeledContent(option.name, value: "Not shown on this iPhone")
        }
    }
}
