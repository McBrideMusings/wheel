import SwiftUI
import WheelKit
import WheelUI

/// An agent's background tasks sheet (HANDOFF.md R10, §4.9): Running rows with a stop button, a
/// live timer and the latest output line; Finished rows with how each ended, opening to its detail.
struct TasksSheet: View {
    let model: PhoneModel
    @ObservedObject var chat: AgentChat
    let close: () -> Void

    var body: some View {
        let running = chat.footer?.tasks ?? []
        let finished = chat.footer?.finished ?? []
        NavigationStack {
            VStack(spacing: 0) {
                SheetHeader(title: "Background tasks", close: close)
                ScrollView {
                    TimelineView(.periodic(from: .now, by: 1)) { timeline in
                        VStack(spacing: 0) {
                            if !running.isEmpty {
                                SectionLabel(title: "Running", count: running.count)
                                ForEach(running) { task in
                                    RunningRow(task: task, now: timeline.date,
                                               canStop: model.serverOffer.has("task_stop") && chat.footer?.stopsTasks == true,
                                               refusal: model.taskStopRefusals[task.id]) {
                                        model.stopTask(chat, task: task.id)
                                    } open: {
                                        // The whole output shows over the transcript, so the sheet goes.
                                        chat.fullTask = task.id
                                        close()
                                    }
                                }
                            }
                            if !finished.isEmpty {
                                SectionLabel(title: "Finished", count: finished.count)
                                ForEach(finished) { task in
                                    NavigationLink(value: task.id) { FinishedRow(task: task) }
                                        .buttonStyle(.plain)
                                        .accessibilityIdentifier("finished task \(task.id)")
                                }
                            }
                            if running.isEmpty && finished.isEmpty {
                                Text("No background tasks")
                                    .racksFont(.toolRow)
                                    .foregroundStyle(Racks.Tone.textSecondary.color)
                                    .padding(.top, Racks.Space.chatSide)
                            }
                        }
                        .padding(.bottom, Racks.Space.chatSide)
                    }
                }
            }
            .background(Racks.Tone.surfaceSheet.color)
            .toolbar(.hidden, for: .navigationBar)
            .navigationDestination(for: String.self) { id in
                if let task = finished.first(where: { $0.id == id }) {
                    TaskDetail(task: task)
                }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .presentationCornerRadius(Racks.Radius.sheet)
        .presentationBackground(Racks.Tone.surfaceSheet.color)
        .environment(\.colorScheme, .dark)
        .accessibilityIdentifier("tasks sheet")
    }
}

/// §4.9's header: a round ✕ at the top left, the title centred, a divider under both.
struct SheetHeader: View {
    let title: String
    let close: () -> Void

    var body: some View {
        ZStack {
            Text(title)
                .racksFont(.sheetTitle)
                .foregroundStyle(Racks.Tone.textPrimary.color)
                .accessibilityAddTraits(.isHeader)
            HStack {
                Button(action: close) {
                    Image(systemName: "xmark")
                        .font(.system(size: Racks.Chat.icon, weight: .semibold))
                        .foregroundStyle(Racks.Tone.textPrimary.color)
                        .frame(width: Racks.Sheet.close, height: Racks.Sheet.close)
                        .background(Racks.Tone.surfaceControl.color, in: Circle())
                        .overlay(Circle().strokeBorder(Racks.Tone.surfaceRaised.color))
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Close")
                .accessibilityIdentifier("sheet close")
                Spacer(minLength: 0)
            }
            .padding(.horizontal, Racks.Chat.headerSide)
        }
        .frame(height: Racks.Sheet.header)
        .padding(.top, Racks.Sheet.headerTop)
        .overlay(alignment: .bottom) {
            Rectangle().fill(Racks.Tone.lineSeparator.color).frame(height: Racks.Chat.hairline)
        }
    }
}

private struct SectionLabel: View {
    let title: String
    let count: Int

    var body: some View {
        HStack(spacing: Racks.Space.gapSmall) {
            Text(title)
            Text("\(count)").monospacedDigit()
            Spacer(minLength: 0)
        }
        .racksFont(.sectionHeader)
        .foregroundStyle(Racks.Tone.textSecondary.color)
        .padding(EdgeInsets(top: Racks.Sheet.sectionTop, leading: Racks.Sheet.sectionSide, bottom: Racks.Space.gap, trailing: Racks.Sheet.sectionSide))
        .accessibilityElement(children: .combine)
    }
}

/// The glyph a task row leads with: `>_` for a command, a person for a subagent.
private struct TaskGlyph: View {
    let kind: RunningTask.Kind

    var body: some View {
        Group {
            if kind == .shell {
                Text(">_").racksFont(.monoInline)
            } else {
                Image(systemName: "person.crop.circle").font(.system(size: Racks.Chat.smallIcon))
            }
        }
        .foregroundStyle(Racks.Tone.textSecondary.color)
        .frame(width: Racks.Sheet.glyph, alignment: .leading)
        .padding(.top, Racks.Sheet.glyphTop)
        .accessibilityHidden(true)
    }
}

/// A row's card: the glyph, the name over its facts, and what sits at its trailing edge.
private struct TaskCard<Facts: View, Trailing: View>: View {
    let task: RunningTask
    @ViewBuilder let facts: Facts
    @ViewBuilder let trailing: Trailing

    var body: some View {
        HStack(alignment: .top, spacing: Racks.Space.gapLarge) {
            TaskGlyph(kind: task.kind)
            VStack(alignment: .leading, spacing: Racks.Sheet.lineGap) {
                Text(task.name.isEmpty ? (task.command ?? task.id) : task.name)
                    .racksFont(.toolRow)
                    .foregroundStyle(Racks.Tone.textPrimary.color)
                    .lineLimit(2)
                    .frame(maxWidth: .infinity, alignment: .leading)
                HStack(spacing: Racks.Space.gapSmall) {
                    Text(task.kind == .shell ? "Shell" : "Agent").foregroundStyle(Racks.Tone.textCode.color)
                    facts
                }
                .racksFont(.caption)
                .lineLimit(1)
            }
            trailing
        }
        .padding(EdgeInsets(top: Racks.Space.cardPadding, leading: Racks.Space.listSide, bottom: Racks.Space.cardPadding, trailing: Racks.Space.cardPadding))
        .background(Racks.Tone.surfaceCard.color, in: RoundedRectangle(cornerRadius: Racks.Sheet.rowRadius, style: .continuous))
        .padding(.horizontal, Racks.Space.listSide)
        .padding(.bottom, Racks.Space.gap)
    }
}

private struct RunningRow: View {
    let task: RunningTask
    let now: Date
    let canStop: Bool
    let refusal: String?
    let stop: () -> Void
    let open: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            TaskCard(task: task) {
                Text([RunningTask.clock(task.elapsed(at: now)), task.percent.map { "\($0)%" }, task.latest].compactMap { $0 }.joined(separator: " · "))
                    .monospacedDigit()
                    .foregroundStyle(Racks.Tone.accent.color)
                    .truncationMode(.tail)
                    .accessibilityIdentifier("task progress \(task.id)")
            } trailing: {
                if canStop {
                    Button(action: stop) {
                        RoundedRectangle(cornerRadius: Racks.Sheet.stopSquareRadius)
                            .fill(Racks.Tone.textCode.color)
                            .frame(width: Racks.Sheet.stopSquare, height: Racks.Sheet.stopSquare)
                            .frame(width: Racks.Sheet.stop, height: Racks.Sheet.stop)
                            .overlay(Circle().strokeBorder(Racks.Tone.textCode.color, lineWidth: Racks.Sheet.stopLine))
                            .frame(width: Racks.Space.hitTarget, height: Racks.Space.hitTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .fixedSize()
                    .padding(.vertical, -(Racks.Space.hitTarget - Racks.Sheet.stop) / 2)
                    .padding(.trailing, -(Racks.Space.hitTarget - Racks.Sheet.stop) / 2)
                    .accessibilityLabel("Stop \(task.name)")
                    .accessibilityIdentifier("stop task \(task.id)")
                }
            }
            if let refusal {
                Text(refusal)
                    .racksFont(.caption)
                    .foregroundStyle(Racks.Tone.stopped.color)
                    .padding(.horizontal, Racks.Sheet.sectionSide)
                    .padding(.bottom, Racks.Space.gap)
            }
        }
        .contentShape(Rectangle())
        .onTapGesture(perform: open)
        .accessibilityElement(children: .contain)
        .accessibilityAction(named: "Show output", open)
        .accessibilityIdentifier("running task \(task.id)")
    }
}

private struct FinishedRow: View {
    let task: RunningTask

    var body: some View {
        TaskCard(task: task) {
            Text(TaskEnding.line(task))
                .monospacedDigit()
                .foregroundStyle(TaskEnding.tone(task).color)
                .accessibilityIdentifier("task end \(task.id)")
        } trailing: {
            Image(systemName: "chevron.right")
                .font(.system(size: Racks.Chat.smallIcon, weight: .semibold))
                .foregroundStyle(Racks.Tone.textTertiary.color)
                .padding(.top, Racks.Sheet.glyphTop)
                .accessibilityHidden(true)
        }
        .contentShape(Rectangle())
    }
}

enum TaskEnding {
    /// `Completed · 38s`, `Failed · exit 1`: how it ended, then how long it ran when no exit code
    /// says more.
    static func line(_ task: RunningTask) -> String {
        guard let end = task.end else { return "Ended" }
        if end.exitCode != nil && end.status != .completed { return end.label }
        guard end.endedMs > task.startedMs, task.startedMs > 0 else { return end.label }
        return "\(end.label) · \(formatElapsed(seconds: Double(end.endedMs - task.startedMs) / 1000))"
    }

    static func tone(_ task: RunningTask) -> Racks.Tone {
        task.end?.status == .failed ? .stopped : .textSecondary
    }
}

/// A finished task opened from its row: how it ended, when, and what it ran and printed last.
private struct TaskDetail: View {
    @Environment(\.dismiss) private var dismiss
    let task: RunningTask

    var body: some View {
        VStack(spacing: 0) {
            ZStack {
                Text(task.name.isEmpty ? task.id : task.name)
                    .racksFont(.sheetTitle)
                    .foregroundStyle(Racks.Tone.textPrimary.color)
                    .lineLimit(1)
                    .padding(.horizontal, Racks.Sheet.close + Racks.Chat.headerSide)
                HStack {
                    Button { dismiss() } label: {
                        Image(systemName: "chevron.left")
                            .font(.system(size: Racks.Chat.backIcon, weight: .semibold))
                            .foregroundStyle(Racks.Tone.textPrimary.color)
                            .frame(width: Racks.Sheet.close, height: Racks.Sheet.close)
                            .background(Racks.Tone.surfaceControl.color, in: Circle())
                            .overlay(Circle().strokeBorder(Racks.Tone.surfaceRaised.color))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Back")
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, Racks.Chat.headerSide)
            }
            .frame(height: Racks.Sheet.header)
            .padding(.top, Racks.Sheet.headerTop)
            .overlay(alignment: .bottom) {
                Rectangle().fill(Racks.Tone.lineSeparator.color).frame(height: Racks.Chat.hairline)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: Racks.Space.gapLarge) {
                    Text(TaskEnding.line(task))
                        .racksFont(.toolRow)
                        .foregroundStyle(TaskEnding.tone(task).color)
                        .accessibilityIdentifier("task detail end")
                    Text(TaskFacts.line(task, now: Date(timeIntervalSince1970: Double(task.end?.endedMs ?? task.startedMs) / 1000)))
                        .racksFont(.caption)
                        .foregroundStyle(Racks.Tone.textSecondary.color)
                        .textSelection(.enabled)
                    if let command = task.command {
                        Text(command)
                            .racksFont(.monoInline)
                            .foregroundStyle(Racks.Tone.textCode.color)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(Racks.Space.gapLarge)
                            .background(Racks.Tone.surfaceCode.color, in: RoundedRectangle(cornerRadius: Racks.Chat.commandRadius, style: .continuous))
                    }
                    if !task.tail.isEmpty {
                        Text(task.tail.joined(separator: "\n"))
                            .racksFont(.toolOutput)
                            .foregroundStyle(Racks.Tone.textCode.color)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(Racks.Space.gapLarge)
                            .background(Racks.Tone.surfaceCode.color, in: RoundedRectangle(cornerRadius: Racks.Chat.commandRadius, style: .continuous))
                            .accessibilityIdentifier("task detail output")
                    }
                }
                .padding(Racks.Space.listSide)
            }
        }
        .background(Racks.Tone.surfaceSheet.color)
        .toolbar(.hidden, for: .navigationBar)
        .accessibilityIdentifier("task detail \(task.id)")
    }
}
