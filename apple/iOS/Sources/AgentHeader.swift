import SwiftUI
import WheelKit
import WheelUI

/// The agent chat's header (HANDOFF.md §4.2): a round back button, a centred pill with the session's title over its
/// space and harness (a tap opens the pane switcher), and a pill holding the context ring (a tap opens the usage card)
/// and a ••• menu.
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
    @State private var usageOpen = false

    private var info: PaneHeaderInfo? { model.logins[pane] }
    private var folder: String? { info?.folder }
    /// The login's weekly window; nil without a reading or without that window.
    private var weekly: UsageWindow? { info?.login?.account?.usage.reading?.window("weekly") }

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
            HStack(spacing: 0) {
                Button {
                    usageOpen = true
                    model.requestHeader(pane, refresh: true)
                } label: {
                    ContextRing(fraction: chat.context?.fraction ?? 0, hot: (chat.context?.percent ?? 0) > 80)
                        .frame(width: Racks.Chat.ring, height: Racks.Chat.ring)
                        .overlay {
                            Text(chat.context.map { "\($0.percent)" } ?? "–")
                                .font(.system(size: Racks.Chat.ringLabel, weight: .semibold).monospacedDigit())
                                .foregroundStyle(Racks.Tone.textPrimary.color)
                        }
                        .frame(width: Racks.Chat.headerInner, height: Racks.Chat.headerInner)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Usage")
                .accessibilityValue(chat.context.map { "context \($0.percent) percent used" } ?? "no figure yet")
                .accessibilityIdentifier("context ring")
                if let settings, let kind = model.kind(ofPane: pane) {
                    PaneMenu(model: model, pane: pane, kind: kind, openSettings: settings) {
                        chatItems
                        Divider()
                    } label: {
                        moreLabel
                    }
                    .accessibilityIdentifier("agent more")
                } else {
                    Menu { chatItems } label: { moreLabel }
                        .accessibilityLabel("More")
                        .accessibilityIdentifier("agent more")
                }
            }
            .padding(.leading, Racks.Chat.headerPillLeading).padding(.trailing, Racks.Chat.headerPillTrailing)
            .frame(height: Racks.Chat.headerControl)
            .racksControl(Capsule())
        }
        .padding(.horizontal, Racks.Chat.headerSide)
        .padding(.vertical, Racks.Space.gap)
        .overlay(alignment: .bottom) { Racks.Tone.lineSeparator.color.frame(height: Racks.Chat.hairline) }
        .task { model.requestHeader(pane) }
        .sheet(isPresented: $usageOpen) {
            card
                .padding(.top, Racks.Space.cardPadding)
                .presentationDetents([.medium])
                .presentationDragIndicator(.visible)
        }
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

    private var moreLabel: some View {
        Image(systemName: "ellipsis").font(.system(size: Racks.Chat.moreIcon, weight: .semibold))
            .foregroundStyle(Racks.Tone.textPrimary.color)
            .frame(width: Racks.Chat.headerInnerWidth, height: Racks.Chat.headerInner)
            .contentShape(Rectangle())
    }

    private var card: some View {
        VStack(alignment: .leading, spacing: 8) {
            row("Model", value: Self.current(of: "model", in: chat.config) ?? "-")
            if let effort = Self.current(of: "thought_level", in: chat.config) { row("Effort", value: effort) }
            row("Account", value: info?.login?.account.map(Self.accountText) ?? "-")
            row("Folder", value: folder ?? "-")
            row("Login folder", value: info?.login?.dir ?? "-")
            if let context = chat.context {
                meter("Context", pct: Double(context.percent), fraction: context.fraction,
                      detail: "\(context.used.formatted()) of \(context.size.formatted()) tokens")
            } else {
                row("Context", value: "No figure yet")
            }
            if let weekly {
                meter(weekly.label, pct: weekly.pct, fraction: weekly.pct / 100,
                      detail: UsageText.resets(weekly.resetsAt) ?? "")
            } else if let login = info?.login {
                row("Weekly", value: login.account?.usage.reading == nil ? "No usage reading for \(login.dir)" : "No weekly window")
            }
        }
        .font(.footnote)
        .padding(.horizontal, 16).padding(.bottom, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityIdentifier("agent-card")
    }

    private func row(_ label: String, value: String) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Text(label).foregroundStyle(.secondary).frame(width: 92, alignment: .leading)
            Text(value).lineLimit(2).truncationMode(.middle)
            Spacer(minLength: 0)
        }
    }

    private func meter(_ label: String, pct: Double, fraction: Double, detail: String) -> some View {
        HStack(alignment: .center) {
            Text(label).foregroundStyle(.secondary).frame(width: 92, alignment: .leading)
            UsageBar(pct: pct, stale: false).frame(height: 6)
            Text(UsageText.percent(pct)).monospacedDigit()
                .foregroundStyle(pct > 80 ? Color.orange : .primary)
            if !detail.isEmpty { Text(detail).foregroundStyle(.secondary).lineLimit(1) }
        }
    }

    static func leaf(_ path: String) -> String {
        path.split(separator: "/").last.map(String.init) ?? path
    }

    private static func accountText(_ account: UsageAccount) -> String {
        [account.name, account.usage.reading?.billing].compactMap { $0 }.joined(separator: " · ")
    }

    /// The label of the choice the option in `category` has now.
    private static func current(of category: String, in options: [ConfigOption]) -> String? {
        guard let option = options.first(where: { $0.category == category }),
              case let .select(current, choices) = option.kind else { return nil }
        return choices.first { $0.value == current }?.name ?? current
    }
}

/// A ring filled to `fraction` in accent, orange when `hot`.
struct ContextRing: View {
    let fraction: Double
    let hot: Bool

    var body: some View {
        ZStack {
            Circle().stroke(Racks.Tone.lineDivider.color, lineWidth: Racks.Chat.ringLine)
            Circle().trim(from: 0, to: fraction)
                .stroke(hot ? Racks.Tone.needsYou.color : Racks.Tone.accent.color, style: StrokeStyle(lineWidth: Racks.Chat.ringLine, lineCap: .round))
                .rotationEffect(.degrees(-90))
        }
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
