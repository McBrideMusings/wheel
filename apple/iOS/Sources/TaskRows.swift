import SwiftUI
import WheelChat
import WheelKit
import WheelUI

/// An agent's running background tasks as rows above its composer: the first `taskRowLimit()`,
/// then "N more". A row has no room for the output line, so it holds the name, the percentage a
/// task printed and the running time. Draws nothing while no task runs.
struct TaskRows: View {
    let tasks: [RunningTask]
    /// The tasks sheet, which lists every task with its stop button and output.
    let open: () -> Void

    var body: some View {
        if !tasks.isEmpty {
            TimelineView(.periodic(from: .now, by: 1)) { timeline in
                VStack(spacing: 0) {
                    ForEach(Array(tasks.prefix(Int(taskRowLimit())).enumerated()), id: \.element.id) { index, task in
                        if index > 0 { rule }
                        Button { press("row \(task.id)") } label: { TaskRow(task: task, now: timeline.date) }
                            .buttonStyle(.plain)
                            .accessibilityIdentifier("task row \(task.id)")
                    }
                    if let more = taskRowsMore(running: UInt32(tasks.count)) {
                        rule
                        Button { press("more") } label: {
                            HStack(spacing: Racks.Space.gapSmall) {
                                Text(more)
                                Image(systemName: "chevron.up").font(.system(size: Racks.Chat.moreIcon, weight: .semibold))
                            }
                            .racksFont(.toolRow)
                            .foregroundStyle(Racks.Tone.accent.color)
                            .frame(maxWidth: .infinity, minHeight: Racks.Chat.taskRow)
                            .contentShape(TaskRowHit())
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("tasks more")
                    }
                }
            }
            .background(Racks.Tone.surfaceCard.color, in: RoundedRectangle(cornerRadius: Racks.Chat.taskRadius, style: .continuous))
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("task rows")
        }
    }

    private var rule: some View {
        Rectangle().fill(Racks.Tone.lineDivider.color).frame(height: Racks.Chat.hairline)
    }

    private func press(_ what: String) {
        Log.info("task rows: \(what) opens the tasks, \(tasks.count) running")
        open()
    }
}

private struct TaskRow: View {
    let task: RunningTask
    let now: Date

    var body: some View {
        HStack(spacing: Racks.Space.gap) {
            Circle()
                .fill((task.quiet(at: now) == nil ? Racks.Tone.done : Racks.Tone.needsYou).color)
                .frame(width: Racks.Chat.taskDot, height: Racks.Chat.taskDot)
                .accessibilityHidden(true)
            Text(task.name.isEmpty ? (task.command ?? task.id) : task.name)
                .foregroundStyle(Racks.Tone.textPrimary.color)
                .lineLimit(1)
            Spacer(minLength: Racks.Space.gap)
            if let percent = task.percent {
                Text("\(percent)%").monospacedDigit()
            }
            Text(RunningTask.clock(task.elapsed(at: now))).monospacedDigit()
        }
        .racksFont(.toolRow)
        .foregroundStyle(Racks.Tone.textSecondary.color)
        .padding(.horizontal, Racks.Space.listSide)
        .frame(height: Racks.Chat.taskRow)
        .contentShape(TaskRowHit())
    }
}

/// A row draws shorter than a hit target, and every row opens the same sheet, so neighbours may overlap.
private struct TaskRowHit: Shape {
    func path(in rect: CGRect) -> Path {
        Path(rect.insetBy(dx: 0, dy: min(0, (rect.height - Racks.Space.hitTarget) / 2)))
    }
}
