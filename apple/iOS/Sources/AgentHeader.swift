import SwiftUI
import WheelKit
import WheelUI

/// The agent chat's header (HANDOFF.md §4.2): a round back button, a centred pill with the session's title over its
/// space and harness (a tap opens the pane switcher), and a pill holding the overview button and
/// a ••• menu.
struct AgentHeader: View {
    let model: PhoneModel
    let pane: String
    let agent: String
    let harness: String
    @ObservedObject var chat: AgentChat
    /// Back to the spaces and sessions; nil where the chat is embedded in another pane, which draws the button disabled.
    let back: (() -> Void)?
    /// The switcher between the space's panes; nil where the chat is embedded in another pane.
    let switcher: (() -> Void)?
    /// Opens voice mode; nil where it is not offered.
    let voice: (() -> Void)?
    /// Opens Settings; with it the ⋯ also holds the pane's actions. Nil where the chat is embedded in another pane.
    var settings: (() -> Void)?
    /// Opens the session overview; nil where the chat is embedded in another pane.
    var overview: (() -> Void)?

    /// The pill's second line: the space, then the harness.
    private var subtitle: String {
        [model.activeSpace?.name, harness].compactMap { $0 }.joined(separator: " · ")
    }

    var body: some View {
        HStack(spacing: Racks.Space.gapSmall) {
            Button { back?() } label: {
                Image(systemName: "chevron.left").font(.system(size: Racks.Chat.backIcon, weight: .semibold))
                    .frame(width: Racks.Chat.headerControl, height: Racks.Chat.headerControl)
                    .racksControl(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Back")
            .accessibilityIdentifier("agent back")
            .disabled(back == nil)
            Button { switcher?() } label: {
                VStack(spacing: 0) {
                    Text(AgentInfo.title(of: agent)).racksFont(.headerTitle)
                        .foregroundStyle(Racks.Tone.textPrimary.color)
                    Text(subtitle).racksFont(.headerSubtitle)
                        .foregroundStyle(Racks.Tone.textSecondary.color)
                }
                .lineLimit(1)
                .padding(.horizontal, Racks.Space.gapLarge)
                .frame(maxWidth: .infinity, minHeight: Racks.Chat.headerControl)
                .racksControl(Capsule())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("agent-header")
            .accessibilityLabel("\(AgentInfo.title(of: agent)), \(subtitle)")
            .accessibilityHint("Shows the space's panes")
            .disabled(switcher == nil)
            HeaderPill(overview: overview) {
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
        }
        .padding(.horizontal, Racks.Chat.headerSide)
        .padding(.vertical, Racks.Space.gap)
        .overlay(alignment: .bottom) { Racks.Tone.lineSeparator.color.frame(height: Racks.Chat.hairline) }
    }

    @ViewBuilder private var chatItems: some View {
        if let switcher { Button("Panes", systemImage: "rectangle.on.rectangle", action: switcher) }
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
