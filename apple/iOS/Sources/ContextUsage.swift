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
                    ContextRing(fraction: chat.context?.fraction ?? 0, hot: (chat.context?.percent ?? 0) >= 80)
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
        }
    }

    private var card: UsageCard {
        let model = [Self.current(of: "model", in: chat.config) ?? "-", Self.current(of: "thought_level", in: chat.config)]
        let weeklyNote: String? = info?.login.map { $0.account?.usage.reading == nil ? "No usage reading for \(FolderPick.tilde($0.dir))" : "No weekly window" }
        return UsageCard(
            context: chat.context.map { .init(percent: Double($0.percent), fraction: $0.fraction,
                detail: "\(ContextUse.short($0.used)) of \(ContextUse.short($0.size)) tokens") },
            weekly: weekly.map { .init(percent: $0.pct, fraction: $0.pct / 100, detail: UsageText.resetsIn($0.resetsAt)) },
            weeklyNote: weeklyNote,
            model: model.compactMap { $0 }.joined(separator: " · "),
            account: info?.login?.account.map(Self.accountText) ?? "-",
            folder: info?.folder.map(FolderPick.tilde) ?? "-")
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

/// The usage sheet: a meter for the context and one for the weekly limit over a box of what the
/// agent runs as. As tall as its content; it scrolls only where that is taller than the screen.
struct UsageCard: View {
    struct Meter {
        let percent: Double
        let fraction: Double
        let detail: String?
    }

    let context: Meter?
    let weekly: Meter?
    /// Why there is no weekly meter; nil while no login is known.
    let weeklyNote: String?
    let model: String
    let account: String
    let folder: String
    @State private var height: CGFloat = 400
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        ScrollView {
            VStack(spacing: 22) {
                meter("Context", context, missing: "No figure yet")
                if weekly != nil || weeklyNote != nil { meter("Weekly", weekly, missing: weeklyNote) }
                VStack(spacing: 0) {
                    fact("Model", model)
                    Divider()
                    fact("Account", account)
                    Divider()
                    fact("Folder", folder)
                }
                .padding(.horizontal, Racks.Space.cardPadding)
                .background(Racks.Tone.surfaceCard.color, in: RoundedRectangle(cornerRadius: Racks.Space.cardPadding))
            }
            .padding(.horizontal, Racks.Space.listSide)
            .padding(.top, 30)
            .padding(.bottom, Racks.Space.gapSmall)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .presentationDetents([.height(height)])
        .presentationDragIndicator(.visible)
        .accessibilityIdentifier("agent-card")
    }

    private func meter(_ label: String, _ meter: Meter?, missing: String?) -> some View {
        VStack(alignment: .leading, spacing: Racks.Space.gapSmall) {
            HStack(alignment: .firstTextBaseline) {
                Text(label).racksFont(.rowTitle).fontWeight(.semibold)
                Spacer()
                if let meter {
                    Text(UsageText.percent(meter.percent))
                        .font(.title.weight(.semibold).monospacedDigit())
                        .foregroundStyle(Self.tone(meter.percent).color)
                }
            }
            if let meter { UsageBar(pct: meter.percent, stale: false).frame(height: Racks.Space.gapSmall) }
            if let detail = meter == nil ? missing : meter?.detail {
                Text(detail).racksFont(.caption).foregroundStyle(Racks.Tone.textSecondary.color)
            }
        }
        .accessibilityElement(children: .combine)
    }

    /// The number warns where `UsageBar` does.
    private static func tone(_ percent: Double) -> Racks.Tone {
        percent >= 95 ? .stopped : percent >= 80 ? .needsYou : .textPrimary
    }

    /// Label beside value; at the accessibility text sizes, label over value.
    private func fact(_ label: String, _ value: String) -> some View {
        let stacked = typeSize.isAccessibilitySize
        let layout = stacked ? AnyLayout(VStackLayout(alignment: .leading)) : AnyLayout(HStackLayout(spacing: Racks.Space.gapLarge))
        return layout {
            Text(label).foregroundStyle(Racks.Tone.textSecondary.color)
            if !stacked { Spacer(minLength: 0) }
            Text(value).lineLimit(stacked ? nil : 2).truncationMode(.middle).multilineTextAlignment(stacked ? .leading : .trailing)
        }
        .racksFont(.treeRow)
        .padding(.vertical, stacked ? Racks.Space.gapSmall : 0)
        .frame(maxWidth: .infinity, minHeight: Racks.Space.hitTarget, alignment: .leading)
        .accessibilityElement(children: .combine)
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
