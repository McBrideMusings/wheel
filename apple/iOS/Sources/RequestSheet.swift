import SwiftUI
import WheelChat
import WheelKit
import WheelUI

/// A permission request in full, as a sheet: who asks and why, what made the harness ask, the command or the edit, the
/// folder, then Deny, Allow and Always allow, and the rule Always allow would add.
struct RequestSheet: View {
    let perm: PermInfo
    /// The asking agent's pane name.
    let name: String
    var mcp: McpCard? = nil
    var logo: (String) async -> UIImage? = { _ in nil }
    let answer: (PermInfo, String) -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Racks.Space.gapLarge) {
                HStack(spacing: Racks.Space.gapSmall) {
                    Circle().fill(Racks.Tone.needsYou.color).frame(width: Racks.Chat.permissionDot, height: Racks.Chat.permissionDot)
                    Text(perm.subagent.map { "\(name), \($0)" } ?? name)
                        .font(.system(size: Racks.TypeRole.sectionHeader.size, weight: .semibold))
                        .foregroundStyle(Racks.Tone.needsYou.color)
                }
                if let mcp {
                    Text(mcp.heading).font(.headline)
                }
                if let reason = perm.reason { Text(reason).font(.callout) }
                if let trigger = Self.triggerLine(perm) {
                    Text(trigger).racksFont(.caption).foregroundStyle(Racks.Tone.textSecondary.color)
                        .accessibilityIdentifier("request trigger")
                }
                if perm.isQuestion {
                    Text(perm.title).font(.callout)
                    QuestionChoices(perm: perm, answer: answer).controlSize(.large)
                } else {
                    if let mcp { McpRequestView(card: mcp, logo: logo) } else { RequestText(perm: perm, fill: .surfaceCard) }
                    if let path = perm.blockedPath ?? perm.edit?.path {
                        Label(path, systemImage: "folder").racksFont(.caption).foregroundStyle(Racks.Tone.textSecondary.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    buttons
                    if let rule = perm.alwaysRule, PermissionKey.always.option(in: perm) != nil {
                        Text("Always allow: \(rule)").racksFont(.caption).foregroundStyle(Racks.Tone.textTertiary.color)
                            .accessibilityIdentifier("request rule")
                    }
                }
            }
            .padding(Racks.Space.listSide)
        }
        .background(Racks.Tone.bgPane.color.ignoresSafeArea())
        .accessibilityIdentifier("request sheet")
    }

    /// "PreToolUse hook (settings): pushes need a human": the event and source of a hook, else the harness's own words.
    static func triggerLine(_ perm: PermInfo) -> String? {
        let why = perm.decisionReason
        guard perm.trigger == "hook", let event = perm.hookEvent else { return why }
        let source = perm.hookSource.map { " (\($0))" } ?? ""
        return "\(event) hook\(source)" + (why.map { ": \($0)" } ?? "")
    }

    private var buttons: some View {
        HStack(spacing: Racks.Space.gapSmall) {
            if let deny = PermissionKey.deny.option(in: perm) { button(deny.name, fill: .surfaceRaised, id: deny.id) }
            if let allow = PermissionKey.allow.option(in: perm) { button(allow.name, fill: .accent, id: allow.id) }
            if let always = PermissionKey.always.option(in: perm) { button("Always\nallow", fill: .surfaceRaised, id: always.id) }
        }
    }

    private func button(_ title: String, fill: Racks.Tone, id: String) -> some View {
        Button { answer(perm, id) } label: {
            Text(title)
                .font(.system(size: Racks.TypeRole.toolRow.size, weight: fill == .accent ? .semibold : .medium))
                .foregroundStyle(fill == .accent ? Racks.Tone.textOnAccent.color : Racks.Tone.textPrimary.color)
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity, minHeight: Racks.Space.hitTarget)
                .background(fill.color, in: Capsule())
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
    }
}

/// What a request asks for, whole: an edit's removed and added lines, else the command.
struct RequestText: View {
    let perm: PermInfo
    let fill: Racks.Tone

    var body: some View {
        Group {
            if let edit = perm.edit {
                VStack(alignment: .leading, spacing: 2) {
                    Text(perm.title).foregroundStyle(Racks.Tone.textCode.color)
                    if !edit.old.isEmpty { lines(edit.old, mark: "−", tone: .needsYou) }
                    lines(edit.new, mark: "+", tone: .done)
                }
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("permission diff")
            } else {
                Text(perm.title)
                    .foregroundStyle(Racks.Tone.textCode.color)
                    .accessibilityIdentifier("permission command")
            }
        }
        .racksFont(.monoInline)
        .textSelection(.enabled)
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, Racks.Space.gap).padding(.horizontal, Racks.Space.gapLarge)
        .background(fill.color, in: RoundedRectangle(cornerRadius: Racks.Chat.commandRadius, style: .continuous))
    }

    private func lines(_ text: String, mark: String, tone: Racks.Tone) -> some View {
        ForEach(Array(text.split(separator: "\n", omittingEmptySubsequences: false).enumerated()), id: \.offset) { _, line in
            Text("\(mark) \(line)").foregroundStyle(tone.color)
        }
    }
}

extension View {
    /// The whole request of `shown`, one of `model`'s, over the screen; an answer closes it.
    func requestSheet(_ shown: Binding<PermInfo?>, model: PhoneModel) -> some View {
        sheet(item: shown) { perm in
            RequestSheet(perm: perm, name: model.askerName(perm.agent), mcp: perm.mcpCard(machine: model.serverName), logo: model.mcpLogo) { perm, choice in
                model.answer(perm, choice)
                shown.wrappedValue = nil
            }
            .presentationDetents([.large])
            .presentationDragIndicator(.visible)
        }
    }
}
