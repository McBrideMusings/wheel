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
                    if let mcp { McpRequestView(card: mcp, logo: logo) } else if let edit = perm.edit { diff(edit) } else { box(perm.title) }
                    if let path = perm.blockedPath ?? perm.edit?.path {
                        Label(path, systemImage: "folder").racksFont(.caption).foregroundStyle(Racks.Tone.textSecondary.color)
                            .lineLimit(2).truncationMode(.middle)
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

    private func box(_ text: String) -> some View {
        Text(text)
            .racksFont(.monoInline)
            .foregroundStyle(Racks.Tone.textCode.color)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(Racks.Space.gapLarge)
            .background(Racks.Tone.surfaceCard.color, in: RoundedRectangle(cornerRadius: Racks.Chat.commandRadius, style: .continuous))
            .textSelection(.enabled)
            .accessibilityIdentifier("permission command")
    }

    private func diff(_ edit: PermEdit) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(Array(edit.old.split(separator: "\n", omittingEmptySubsequences: false).enumerated()), id: \.offset) { _, line in
                if !edit.old.isEmpty { Text("− \(line)").foregroundStyle(Racks.Tone.needsYou.color) }
            }
            ForEach(Array(edit.new.split(separator: "\n", omittingEmptySubsequences: false).enumerated()), id: \.offset) { _, line in
                Text("+ \(line)").foregroundStyle(Racks.Tone.done.color)
            }
        }
        .racksFont(.monoInline)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(Racks.Space.gapLarge)
        .background(Racks.Tone.surfaceCard.color, in: RoundedRectangle(cornerRadius: Racks.Chat.commandRadius, style: .continuous))
        .accessibilityIdentifier("permission diff")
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

/// A request above the composer as one slim bar: the harness icon, the command on one line, Deny, Allow and a chevron.
/// A tap anywhere but Deny and Allow opens the whole request; Always allow lives in the sheet only.
struct PermissionStrip: View {
    let perm: PermInfo
    let harness: String
    let answer: (PermInfo, String) -> Void
    let more: () -> Void

    var body: some View {
        HStack(spacing: Racks.Space.gapSmall) {
            PaneTile.agent(harness).image(size: 22).accessibilityHidden(true)
            Text(perm.shownTitle)
                .racksFont(.monoInline)
                .foregroundStyle(Racks.Tone.textCode.color)
                .lineLimit(1).truncationMode(.tail)
                .frame(maxWidth: .infinity, alignment: .leading)
            if let deny = PermissionKey.deny.option(in: perm) { pill(deny.name, fill: .surfaceRaised, id: deny.id) }
            if let allow = PermissionKey.allow.option(in: perm) { pill(allow.name, fill: .accent, id: allow.id) }
            Image(systemName: "chevron.right").font(.system(size: Racks.Chat.smallIcon, weight: .semibold))
                .foregroundStyle(Racks.Tone.textSecondary.color)
                .accessibilityHidden(true)
        }
        .padding(.horizontal, Racks.Space.gapLarge)
        .frame(minHeight: Racks.Space.hitTarget + 8)
        .background(Racks.Tone.surfaceCard.color, in: RoundedRectangle(cornerRadius: Racks.Radius.permissionCard, style: .continuous))
        .contentShape(Rectangle())
        .onTapGesture(perform: more)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("permission strip")
        .accessibilityAction(named: "Show the request", more)
        .onAppear { Log.info("permission strip \(perm.id): trigger=\(RequestSheet.triggerLine(perm) ?? "-") buttons=\(perm.options.map(\.name).joined(separator: ","))") }
    }

    private func pill(_ title: String, fill: Racks.Tone, id: String) -> some View {
        Button { answer(perm, id) } label: {
            Text(title)
                .font(.system(size: Racks.TypeRole.toolRow.size, weight: fill == .accent ? .semibold : .medium))
                .foregroundStyle(fill == .accent ? Racks.Tone.textOnAccent.color : Racks.Tone.textPrimary.color)
                .padding(.horizontal, Racks.Space.gapLarge)
                .frame(minHeight: Racks.Space.hitTarget - 8)
                .background(fill.color, in: Capsule())
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
    }
}
