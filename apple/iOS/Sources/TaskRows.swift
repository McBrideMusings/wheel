import SwiftUI
import WheelChat
import WheelKit
import WheelUI

/// An agent's running background tasks as rows above its composer: the first `taskRowLimit()`,
/// then "N more", with its subagents together on one line under them, which stays once they
/// have finished, until the person's next message starts. A row has no room for the output line, so it holds the name, the percentage a
/// task printed and the running time. Draws nothing with no task running and no subagent listed.
struct TaskRows: View {
    let running: [RunningTask]
    let finished: [RunningTask]
    /// When the person last asked something, on wheeld's clock.
    let askedMs: UInt64?
    /// The tasks sheet, which lists every task with its stop button and output.
    let open: () -> Void

    var body: some View {
        if !running.isEmpty {
            TimelineView(.periodic(from: .now, by: 1)) { rows(at: $0.date) }
        } else if subagents(at: .now) != nil {
            // Finished times stand still, so nothing ticks.
            rows(at: .now)
        }
    }

    private func subagents(at now: Date) -> Subagents? {
        RunningTask.subagents(running: running, finished: finished, askedMs: askedMs, at: now)
    }

    private func rows(at now: Date) -> some View {
        let subagents = subagents(at: now)
        let tasks = subagents == nil ? running : running.filter { !$0.isSubagent }
        return VStack(spacing: 0) {
            ForEach(Array(tasks.prefix(Int(taskRowLimit())).enumerated()), id: \.element.id) { index, task in
                if index > 0 { rule }
                Button { press("row \(task.id)") } label: { TaskRow(task: task, now: now) }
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
            if let subagents {
                if !tasks.isEmpty { rule }
                Button { press("subagents") } label: { SubagentLine(subagents: subagents) }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("subagents")
            }
        }
        .background(Racks.Tone.surfaceCard.color, in: RoundedRectangle(cornerRadius: Racks.Chat.taskRadius, style: .continuous))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("task rows")
    }

    private var rule: some View {
        Rectangle().fill(Racks.Tone.lineDivider.color).frame(height: Racks.Chat.hairline)
    }

    private func press(_ what: String) {
        Log.info("task rows: \(what) opens the tasks, \(running.count) running")
        open()
    }
}

/// The subagents as one line: how they stand, the latest one and how many are done.
private struct SubagentLine: View {
    let subagents: Subagents

    var body: some View {
        HStack(spacing: Racks.Space.gap) {
            // As wide as a task's dot, so both rows' words start at one edge.
            mark.frame(width: Racks.Chat.taskDot)
            Text(subagents.current).foregroundStyle(Racks.Tone.textPrimary.color).lineLimit(1)
            Text("· \(subagents.count)").monospacedDigit().fixedSize()
            Spacer(minLength: Racks.Space.gap)
            Image(systemName: "chevron.up").font(.system(size: Racks.Chat.moreIcon, weight: .semibold))
        }
        .racksFont(.toolRow)
        .foregroundStyle(Racks.Tone.textSecondary.color)
        .padding(.horizontal, Racks.Space.listSide)
        .frame(height: Racks.Chat.taskRow)
        .contentShape(TaskRowHit())
        .accessibilityElement(children: .combine)
    }
}

private extension SubagentLine {
    @ViewBuilder var mark: some View {
        switch subagents.state {
        case .working: ProgressView().controlSize(.mini).tint(Racks.Tone.accent.color)
        case .done: Image(systemName: "checkmark").font(.system(size: Racks.Chat.moreIcon, weight: .semibold)).foregroundStyle(Racks.Tone.done.color).accessibilityLabel("Done")
        case .failed: Image(systemName: "xmark").font(.system(size: Racks.Chat.moreIcon, weight: .semibold)).foregroundStyle(Racks.Tone.stopped.color).accessibilityLabel("Failed")
        }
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
