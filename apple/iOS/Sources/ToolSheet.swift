import SwiftUI
import UIKit
import WheelKit
import WheelUI

/// One tool call opened from its line (HANDOFF.md R11, §4.9): how it stands, how long it ran, its
/// exit code and folder; what the agent said it does; the command and its output, each with a copy
/// button; and, for a command, a button that runs it again in a terminal pane.
struct ToolSheet: View {
    let model: PhoneModel
    @ObservedObject var chat: AgentChat
    let rowID: Int
    let close: () -> Void

    var body: some View {
        // Read live: the call keeps running, and its output and exit code arrive while the sheet is open.
        let row = chat.transcript.rows.first { $0.id == rowID }
        VStack(spacing: 0) {
            if let row, case let .tool(title, kind, status, content, detail) = row.kind {
                let call = ToolSheetCall(row: row, title: title, kind: kind, status: status, content: content,
                                         detail: detail, footer: chat.footer)
                SheetHeader(title: call.heading, close: close)
                ScrollView {
                    ToolSheetBody(call: call, rerun: rerun(call))
                        .padding(EdgeInsets(top: Racks.Space.listSide, leading: Racks.Space.chatSide,
                                            bottom: Racks.Space.chatSide, trailing: Racks.Space.chatSide))
                }
            } else {
                SheetHeader(title: "Tool call", close: close)
                Spacer(minLength: 0)
            }
        }
        .background(Racks.Tone.surfaceSheet.color)
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        .presentationCornerRadius(Racks.Radius.sheet)
        .presentationBackground(Racks.Tone.surfaceSheet.color)
        .environment(\.colorScheme, .dark)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("tool sheet")
        .onAppear { Log.info("tool sheet opened: call \(row?.toolCall ?? "?") row \(rowID)") }
        .onDisappear { Log.info("tool sheet closed: call \(row?.toolCall ?? "?") row \(rowID)") }
    }

    /// Rerun for a command whose folder is known, where wheeld can open a terminal pane.
    private func rerun(_ call: ToolSheetCall) -> (() -> Void)? {
        guard let line = call.rerunLine, model.serverOffer.has("pane_run") else { return nil }
        return {
            Log.info("tool sheet rerun: call \(call.row.toolCall ?? "?") in \(call.folder ?? "?")")
            if model.runCommand(line, beside: chat.name) { close() }
        }
    }
}

/// What the sheet shows of one call, worked out from its row and the agent's footer.
struct ToolSheetCall {
    let row: TranscriptRow
    let title: String
    let kind: String
    let status: String
    let content: [ToolContent]
    let detail: String?
    let footer: AgentFooter?

    enum Badge: Equatable {
        case running, completed, failed, stopped

        var label: String {
            switch self {
            case .running: "Running"
            case .completed: "Completed"
            case .failed: "Failed"
            case .stopped: "Stopped"
            }
        }

        var tone: Racks.Tone {
            switch self {
            case .running: .working
            case .completed: .done
            case .failed: .stopped
            case .stopped: .textSecondary
            }
        }
    }

    var badge: Badge {
        if status == "completed" { return .completed }
        if status == "failed" { return .failed }
        return row.open ? .running : .stopped
    }

    /// The sheet's title: what kind of call it is.
    var heading: String {
        switch kind {
        case "execute": "Command"
        case "read": "Read"
        case "edit": "Edit"
        case "delete": "Delete"
        case "search": "Search"
        case "fetch": "Fetch"
        case "subagent": "Agent"
        case "skill": "Skill"
        default: "Tool call"
        }
    }

    var isCommand: Bool { kind == "execute" }

    /// The agent's own words for the call, when its title is a description and not the command.
    var description: String? { detail == nil ? nil : title }

    /// What the call ran on: the command, or for another tool its title.
    var input: String { detail ?? title }

    /// The agent's folder, `~` for its home.
    var folder: String? { footer.map(\.shownDirectory) }

    /// `38s · exit 0 · ~/Projects/wheel`: each part the sheet knows.
    func meta(now: Date) -> String {
        var parts: [String] = []
        if let seconds = row.elapsed(now: now) { parts.append(formatElapsed(seconds: seconds)) }
        if let code = row.exitCode { parts.append("exit \(code)") }
        if let folder { parts.append(folder) }
        return parts.joined(separator: " · ")
    }

    /// The call's text output, whole, as copy takes it.
    var output: String {
        content.compactMap { item -> String? in
            switch item {
            case let .text(text): text
            case let .diff(path, _, new): "\(path)\n\(new)"
            default: nil
            }
        }.joined(separator: "\n")
    }

    /// The output as the sheet draws it: "Running…" while the call runs and has printed nothing,
    /// the last `outputShown` characters of a long one.
    var shownOutput: String {
        let all = output
        if all.isEmpty { return row.open ? "Running…" : "No output" }
        guard all.count > Racks.Sheet.outputShown else { return all }
        return "…\n" + all.suffix(Racks.Sheet.outputShown)
    }

    /// The line Rerun types into a new terminal: into the agent's folder, then the command.
    var rerunLine: String? {
        guard isCommand, let directory = footer?.directory, !directory.isEmpty else { return nil }
        return "cd \(Self.quoted(directory)) && \(input)"
    }

    /// `path` as one shell word.
    static func quoted(_ path: String) -> String {
        "'" + path.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }
}

private struct ToolSheetBody: View {
    let call: ToolSheetCall
    let rerun: (() -> Void)?

    var body: some View {
        VStack(alignment: .leading, spacing: Racks.Space.gapLarge) {
            TimelineView(.periodic(from: .now, by: 1)) { timeline in
                HStack(spacing: Racks.Space.gapSmall) {
                    Text(call.badge.label)
                        .racksFont(.caption)
                        .foregroundStyle(call.badge.tone.color)
                        .padding(.vertical, Racks.Sheet.badgeVertical)
                        .padding(.horizontal, Racks.Sheet.badgeSide)
                        .background(call.badge.tone.color.opacity(Racks.Sheet.badgeFill),
                                    in: RoundedRectangle(cornerRadius: Racks.Sheet.badgeRadius, style: .continuous))
                        .accessibilityIdentifier("tool badge")
                    Text(call.meta(now: timeline.date))
                        .racksFont(.caption)
                        .monospacedDigit()
                        .foregroundStyle(Racks.Tone.textSecondary.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .accessibilityIdentifier("tool meta")
                }
            }
            if let description = call.description {
                Text(description)
                    .racksFont(.sheetDescription)
                    .foregroundStyle(Racks.Tone.textPrimary.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("tool description")
            }
            Block(label: call.isCommand ? "Command" : "Input", text: call.input, copy: call.input,
                  font: .monoInline, fill: .surfaceCard, id: "tool input")
            Block(label: "Output", text: call.shownOutput, copy: call.output,
                  font: .toolOutput, fill: .surfaceOutput, id: "tool output")
            if let rerun {
                Button(action: rerun) {
                    HStack(spacing: Racks.Space.gapSmall) {
                        Text(">_").racksFont(.monoInline)
                        Text("Rerun in a terminal pane").racksFont(.sectionHeader).fontWeight(.regular)
                    }
                    .foregroundStyle(Racks.Tone.textPrimary.color)
                    .frame(maxWidth: .infinity, minHeight: Racks.Sheet.action)
                    .background(Racks.Tone.surfaceCard.color, in: Capsule())
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .padding(.top, Racks.Sheet.badgeVertical)
                .accessibilityIdentifier("tool rerun")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// A labelled code block with a copy button at the end of its label.
private struct Block: View {
    let label: String
    let text: String
    let copy: String
    let font: Racks.TypeRole
    let fill: Racks.Tone
    let id: String

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 0) {
                Text(label)
                    .racksFont(.sectionHeader)
                    .fontWeight(.regular)
                    .foregroundStyle(Racks.Tone.textSecondary.color)
                Spacer(minLength: 0)
                Button {
                    UIPasteboard.general.string = copy
                    Log.info("tool sheet copy: \(label) \(copy.utf8.count) bytes")
                } label: {
                    Image(systemName: "doc.on.doc")
                        .font(.system(size: Racks.Chat.icon))
                        .foregroundStyle(Racks.Tone.textCode.color)
                        .frame(width: Racks.Sheet.copy, height: Racks.Sheet.copy)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Copy \(label.lowercased())")
                .accessibilityIdentifier("copy \(id)")
            }
            .padding(.top, Racks.Sheet.labelTop)
            Text(text)
                .racksFont(font)
                .foregroundStyle(Racks.Tone.textCode.color)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, Racks.Sheet.blockVertical)
                .padding(.horizontal, Racks.Sheet.blockSide)
                .background(fill.color, in: RoundedRectangle(cornerRadius: Racks.Sheet.blockRadius, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: Racks.Sheet.blockRadius, style: .continuous)
                    .strokeBorder(Racks.Tone.lineHairline.color))
                .accessibilityIdentifier(id)
        }
    }
}
