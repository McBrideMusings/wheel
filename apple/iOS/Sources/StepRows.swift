import SwiftUI
import WheelChat
import WheelKit
import WheelUI

/// The steps an agent lists for its work, above its composer: how many are done, the one it is on
/// and the next. A tap opens every step; a finished list is its last step alone.
struct StepRows: View {
    let list: StepList
    /// The key of the list the person opened.
    @State private var opened: String?

    /// The rows of an open list on screen before it scrolls.
    private static let shown = 10

    private var open: Bool { opened == list.key }
    private var rows: [StepRow] { open ? list.rows : list.folded }

    var body: some View {
        VStack(spacing: 0) {
            Button(action: toggle) { head }
                .buttonStyle(.plain)
                .accessibilityIdentifier("steps")
                .accessibilityHint(open ? "Hides the other steps" : "Shows every step")
                // Over the rows, since its touch area reaches past its drawn height.
                .zIndex(1)
            ScrollView {
                VStack(spacing: 0) {
                    ForEach(Array(rows.enumerated()), id: \.offset) { index, row in
                        StepLine(row: row).accessibilityIdentifier("step \(index)")
                    }
                }
            }
            .scrollBounceBehavior(.basedOnSize)
            .frame(height: CGFloat(min(rows.count, Self.shown)) * Racks.Chat.taskRow)
            .clipShape(UnevenRoundedRectangle(bottomLeadingRadius: Racks.Chat.taskRadius, bottomTrailingRadius: Racks.Chat.taskRadius, style: .continuous))
        }
        .background(Racks.Tone.surfaceCard.color, in: RoundedRectangle(cornerRadius: Racks.Chat.taskRadius, style: .continuous))
        .accessibilityElement(children: .contain)
    }

    private var head: some View {
        HStack(spacing: Racks.Space.gap) {
            StepMarkView(mark: list.mark)
            if let last = list.finished {
                Text(last).foregroundStyle(Racks.Tone.textPrimary.color).lineLimit(1)
                Text("· \(list.count)").monospacedDigit().fixedSize()
            } else {
                Text(list.count).monospacedDigit()
            }
            Spacer(minLength: Racks.Space.gap)
            Image(systemName: open ? "chevron.down" : "chevron.up").font(.system(size: Racks.Chat.moreIcon, weight: .semibold)).accessibilityHidden(true)
        }
        .racksFont(.toolRow)
        .foregroundStyle(Racks.Tone.textSecondary.color)
        .padding(.horizontal, Racks.Space.listSide)
        .frame(height: Racks.Chat.taskRow)
        .contentShape(TaskRowHit())
        .accessibilityElement(children: .combine)
    }

    private func toggle() {
        Log.info("steps: \(open ? "folded" : "opened"), \(list.count)")
        opened = open ? nil : list.key
    }
}

private struct StepLine: View {
    let row: StepRow

    var body: some View {
        HStack(spacing: Racks.Space.gap) {
            StepMarkView(mark: row.mark)
            Text(row.text).foregroundStyle(tone.color).lineLimit(1)
            Spacer(minLength: 0)
        }
        .racksFont(.toolRow)
        .padding(.horizontal, Racks.Space.listSide)
        .frame(height: Racks.Chat.taskRow)
        .accessibilityElement(children: .combine)
    }

    private var tone: Racks.Tone {
        switch row.mark {
        case .working, .paused: .textPrimary
        case .done: .textSecondary
        case .waiting: .textTertiary
        }
    }
}

private struct StepMarkView: View {
    let mark: StepMark

    var body: some View {
        // As wide as a task's dot, so every row's words start at one edge.
        symbol.font(.system(size: Racks.Chat.moreIcon, weight: .semibold)).frame(width: Racks.Chat.taskDot)
    }

    @ViewBuilder private var symbol: some View {
        switch mark {
        case .done: Image(systemName: "checkmark").foregroundStyle(Racks.Tone.done.color).accessibilityLabel("Done")
        case .working: ProgressView().controlSize(.mini).tint(Racks.Tone.accent.color).accessibilityLabel("In progress")
        case .paused: Image(systemName: "circle").foregroundStyle(Racks.Tone.accent.color).accessibilityLabel("Paused")
        case .waiting: Image(systemName: "circle").foregroundStyle(Racks.Tone.textTertiary.color).accessibilityLabel("Not started")
        }
    }
}
