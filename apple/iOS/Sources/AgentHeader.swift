import SwiftUI
import WheelKit
import WheelUI

/// The agent chat's header: the shared page header (a round back button, the pane's tile and name over
/// `space · session · machine`) with the panes stack and a ••• menu at the right.
struct AgentHeader: View {
    let model: PhoneModel
    let pane: String
    let agent: String
    let harness: String
    @ObservedObject var chat: AgentChat
    /// Back to the spaces and sessions; nil where the chat is embedded in another pane, which draws the button disabled.
    let back: (() -> Void)?
    /// The panes stack; nil where the chat is embedded in another pane, which draws the ••• alone.
    let stack: PaneStackButton?
    /// Opens voice mode; nil where it is not offered.
    let voice: (() -> Void)?
    /// Opens Settings; with it the ⋯ also holds the pane's actions. Nil where the chat is embedded in another pane.
    var settings: (() -> Void)?
    /// Opens the session overview, from the ⋯; nil where the chat is embedded in another pane.
    var overview: (() -> Void)?

    var body: some View {
        PageHeader(title: AgentInfo.title(of: agent), subtitle: model.pageSubtitle,
                   kind: model.kind(ofPane: pane), back: back) {
            if let stack {
                StackPill(stack: stack) { more }
            } else {
                more
                    .padding(.horizontal, Racks.Chat.headerPillLeading)
                    .frame(height: Racks.Chat.headerControl)
                    .racksControl(Capsule())
            }
        }
    }

    @ViewBuilder private var more: some View {
        if let settings, let kind = model.kind(ofPane: pane) {
            PaneMenu(model: model, pane: pane, kind: kind, openSettings: settings) {
                chatItems
                Divider()
            } label: {
                HeaderPillIcon(symbol: "ellipsis")
            }
            .accessibilityIdentifier("agent more")
        } else {
            Menu { chatItems } label: { HeaderPillIcon(symbol: "ellipsis") }
                .accessibilityLabel("More")
                .accessibilityIdentifier("agent more")
        }
    }

    @ViewBuilder private var chatItems: some View {
        if let overview { Button("Overview", systemImage: "square.grid.2x2", action: overview) }
        if let voice { Button("Voice mode", systemImage: "waveform", action: voice).disabled(!model.isConnected) }
        if let mode = chat.config.first(where: { $0.category == "mode" }), case let .select(current, choices) = mode.kind {
            // A picker in a menu is a submenu, which ignores `disabled`, so with no server it gives way to a button that is off.
            if model.isConnected {
                Picker(mode.name, selection: Binding(get: { current }, set: { model.setConfig(chat, mode, to: $0) })) {
                    ForEach(choices) { Text($0.name).tag($0.value) }
                }
            } else {
                Button(mode.name) {}.disabled(true)
            }
        }
    }

    static func leaf(_ path: String) -> String {
        path.split(separator: "/").last.map(String.init) ?? path
    }
}

extension View {
    /// A Racks control's fill and hairline edge (HANDOFF.md §4.2): `surface.control` inside `shape`.
    func racksControl<S: InsettableShape>(_ shape: S) -> some View {
        background(Racks.Tone.surfaceControl.color, in: shape)
            .overlay { shape.strokeBorder(Racks.Tone.lineHairline.color, lineWidth: Racks.Chat.hairline) }
            .foregroundStyle(Racks.Tone.textPrimary.color)
    }
}
