import SwiftUI
import WheelKit
import WheelUI

/// The context ring with its percent, in the composer's row; a tap opens the usage card.
struct ContextButton: View {
    @Environment(\.composerControlHidden) private var concealed
    let model: PhoneModel
    let pane: String
    @ObservedObject var chat: AgentChat
    @State private var usageOpen = false

    private var info: PaneHeaderInfo? { model.logins[pane] }
    /// The login's weekly window; nil without a reading or without that window.
    private var weekly: UsageWindow? { info?.login?.account?.usage.reading?.window("weekly") }

    var body: some View {
        // Gone from the tree while the composer is closed; what it presents hangs on the stack, which stays.
        ZStack {
            if !concealed {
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
                        .frame(width: Racks.Chat.composerButton, height: Racks.Space.hitTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Usage")
                .accessibilityValue(chat.context.map { "context \($0.percent) percent used" } ?? "no figure yet")
                .accessibilityIdentifier("context ring")
            }
        }
        .task { model.requestHeader(pane) }
        .sheet(isPresented: $usageOpen) {
            card
                .padding(.top, Racks.Space.cardPadding)
                .presentationDetents([.medium])
                .presentationDragIndicator(.visible)
        }
    }

    private var card: some View {
        VStack(alignment: .leading, spacing: 8) {
            row("Model", value: Self.current(of: "model", in: chat.config) ?? "-")
            if let effort = Self.current(of: "thought_level", in: chat.config) { row("Effort", value: effort) }
            row("Account", value: info?.login?.account.map(Self.accountText) ?? "-")
            row("Folder", value: info?.folder ?? "-")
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
