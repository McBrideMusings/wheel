import SwiftUI
import WheelKit
import WheelUI

/// An agent pane on the phone: the agent's conversation, the request it waits on, and a composer,
/// all from WheelUI and bound to the agent the daemon holds.
struct AgentPane: View {
    let model: PhoneModel
    let pane: String
    let agent: String
    let harness: String
    @ObservedObject var chat: AgentChat
    /// The header's back button and title pill: the spaces and sessions, and the space's panes.
    /// Nil where the chat is embedded in another pane, which has no carousel to go back to.
    var back: (() -> Void)?
    var switcher: (() -> Void)?
    /// Opens Settings from the header's ⋯, which then holds the pane's actions; nil where the chat is embedded.
    var settings: (() -> Void)?
    /// Opens the session overview; nil where the chat is embedded in another pane.
    var overview: (() -> Void)?
    @State private var keyboardUp = false
    @State private var tasksOpen = false
    /// The request whose sheet is open.
    @State private var requestShown: PermInfo?
    /// The transcript row of the tool call whose sheet is open.
    @State private var toolRow: ToolRowID?
    @AppStorage(ComposerButtons.dictation) private var showsDictation = true
    @AppStorage(ComposerButtons.voice) private var showsVoice = true

    var body: some View {
        let mine = model.perms.filter { $0.agent == chat.name }
        // A carded agent's requests wait above this composer too, after this agent's own.
        let carded = model.cardedAgents(in: chat)
        let asking = mine + model.perms.filter { $0.agent != chat.name && carded.contains($0.agent) }
        let tray = model.trays[pane]
        VStack(spacing: 0) {
            AgentHeader(model: model, pane: pane, agent: agent, harness: harness, chat: chat,
                        back: back, switcher: switcher, voice: openVoice, settings: settings, overview: overview)
            TranscriptView(
                chat: chat,
                empty: "Give this agent a task.",
                permissions: PermissionQueue(agent: chat.name, perms: model.perms),
                look: model.appearance(forAgent: chat.name),
                earlier: model.earlier(for: pane)
            )
            .environment(\.chatLinks, model.links)
            .environment(\.chatCards, ChatCard.cards(model))
            .environment(\.chatAgentRows, ChatCard.agentRows(model))
            .environment(\.openToolCall) { toolRow = ToolRowID(id: $0) }
            // While the keyboard is up, a tap or a drag on the conversation hides it (design §8.1). A layer over the
            // transcript takes them: the list's own scroll and its rows never see a touch in the empty space under a short
            // conversation. The pager is an ancestor, so its sideways swipe still changes page through the layer.
            .overlay {
                if keyboardUp {
                    Color.clear
                        .contentShape(Rectangle())
                        .onTapGesture { hideKeyboard("tap") }
                        .simultaneousGesture(DragGesture(minimumDistance: 8).onChanged { _ in hideKeyboard("drag") })
                        .accessibilityHidden(true)
                }
            }
            .overlay { TaskFullView(chat: chat) { model.readTaskOutput(chat, task: $0) } }
            StatusLine(waiting: !asking.isEmpty, tasks: chat.footer?.tasks.count ?? 0) { tasksOpen = true }
                .padding(.horizontal, Racks.Space.chatSide)
            if let notice = chat.notice {
                Notice(text: notice) { model.dismissNotice(chat) }
                    .padding([.horizontal, .top], 10)
            }
            if let perm = asking.first, !perm.isQuestion {
                PermissionStrip(perm: perm, harness: harness, answer: model.answer) { requestShown = perm }
                    .padding(.horizontal, Racks.Space.bottomSide)
                    .padding(.top, Racks.Space.gap)
            } else if let perm = asking.first {
                PermissionCard(perm: perm, count: asking.count, answer: model.answer,
                               asker: perm.agent == chat.name ? nil : "\(perm.agent) \(perm.isQuestion ? "asks" : "wants to run")")
                    .padding(.horizontal, Racks.Space.bottomSide)
                    .padding(.top, Racks.Space.gap)
            }
            if !chat.isBusy, model.appearance(forAgent: chat.name).suggestions {
                SuggestionChips(replies: Self.suggestions(chat.transcript)) { reply in
                    Log.info("suggestion chip: \(reply)")
                    model.send(chat, reply: reply)
                }
                .padding(.top, Racks.Space.gap)
            }
            Composer(
                placeholder: chat.isBusy ? "Queue for after this turn…"
                    : "Reply to \(AgentInfo.title(of: agent)) or hold to talk",
                draft: $chat.draft,
                error: chat.error,
                enabled: model.isConnected,
                send: { model.send(chat, attachments: tray) },
                // A phone's files are not on the Mac the agent runs on, so a pick is uploaded
                // there first and its Mac path goes into the message; a server too old to take
                // uploads gets no attach control.
                pickFiles: nil,
                attachMenu: tray.map {
                    AnyView(AttachMenu(tray: $0, canAttach: model.canAttach,
                                       clear: AgentPanes.canClear(harness: harness) ? { model.clearChat(chat) } : nil))
                },
                attachments: tray?.chips ?? [],
                removeAttachment: { tray?.remove($0) },
                retryAttachment: { tray?.retry($0) },
                focusRequest: chat.composerFocusRequest,
                skills: chat.accepted(model.agents.first { $0.name == agent }?.skills ?? [], agent: agent),
                skillPrefix: SkillSearch.prefix(ofAgent: agent),
                busy: chat.isBusy,
                stop: { model.cancel(chat) },
                takeBack: { chat.takeBack() },
                awaitingPermission: !mine.isEmpty,
                accessory: AnyView(ModelButton(model: model, pane: pane, chat: chat)),
                dictation: showsDictation ? chat.name : nil,
                voice: showsVoice ? openVoice : nil,
                meter: AnyView(ContextButton(model: model, pane: pane, chat: chat))
            )
            .padding(.horizontal, Racks.Space.bottomSide)
            .padding(.top, Racks.Space.gap)
        }
        .background(Racks.Tone.bgPane.color)
        // The Racks style is dark only (HANDOFF.md §1); the chat's system colours follow it.
        .environment(\.colorScheme, .dark)
        .sheet(item: $requestShown) { perm in
            RequestSheet(perm: perm) { perm, choice in
                model.answer(perm, choice)
                requestShown = nil
            }
            .presentationDetents([.medium, .large])
            .presentationDragIndicator(.visible)
        }
        .sheet(isPresented: $tasksOpen) {
            TasksSheet(model: model, chat: chat) { tasksOpen = false }
        }
        .sheet(item: $toolRow) { row in
            ToolSheet(model: model, chat: chat, rowID: row.id) { toolRow = nil }
        }
        // Voice mode covers the pane it was opened in; a pane swiped away from, or a button, leaves the pill.
        .overlay {
            if model.voice.agent == chat.name, model.voice.stage != .off, model.voice.layout == .layer {
                VoiceLayer(model: model, pane: pane, chat: chat, tray: tray, harness: harness)
            }
        }
        .onDisappear {
            if model.voice.agent == chat.name, model.voice.layout == .layer { model.voice.shrink() }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("agent pane \(pane)")
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in keyboardUp = true }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in keyboardUp = false }
    }

    /// The replies the agent's last reply offers in its ```suggestions block, when that reply ends the conversation.
    static func suggestions(_ transcript: Transcript) -> [String] {
        guard case let .agent(text)? = transcript.rows.last?.kind else { return [] }
        return SuggestionsFence.split(text).replies
    }

    /// Voice mode for this chat; nil where wheeld does not offer it.
    private var openVoice: (() -> Void)? {
        model.voiceOffered ? { model.openVoice(chat, pane: pane, harness: harness) } : nil
    }

    private func hideKeyboard(_ how: String) {
        guard keyboardUp else { return }
        keyboardUp = false
        let hidden = UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        Log.info("transcript \(how): keyboard \(hidden ? "hidden" : "was not up")")
    }
}

/// The replies an agent's last reply suggests (HANDOFF.md R14): 32 pt outlined capsules above the composer that scroll
/// sideways when they do not fit. A tap sends the chip as the reply.
struct SuggestionChips: View {
    let replies: [String]
    let send: (String) -> Void

    var body: some View {
        if !replies.isEmpty {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: Racks.Space.gapSmall) {
                    ForEach(replies, id: \.self) { reply in
                        Button { send(reply) } label: {
                            Text(reply)
                                .racksFont(.caption)
                                .foregroundStyle(Racks.Tone.textPrimary.color)
                                .lineLimit(1)
                                .padding(.horizontal, Racks.Space.gapLarge)
                                .frame(height: Racks.Radius.chip * 2)
                                .overlay(Capsule().strokeBorder(Racks.Tone.lineDivider.color, lineWidth: Racks.Chat.hairline))
                                .contentShape(Capsule())
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("suggestion \(reply)")
                    }
                }
                .padding(.horizontal, Racks.Space.bottomSide)
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("suggestions")
        }
    }
}

/// A request waiting on a person, above the composer (HANDOFF.md §4.5): an orange dot and "Wants to run", why the agent
/// asks, the command in mono, then Deny, a filled Allow and a ••• holding the lasting allowances.
struct PermissionCard: View {
    let perm: PermInfo
    let count: Int
    let answer: (PermInfo, String) -> Void
    /// Who is asking, when the asker is not an agent: a web pane's refresh command.
    var asker: String?

    var body: some View {
        VStack(alignment: .leading, spacing: Racks.Space.gap) {
            HStack(spacing: Racks.Space.gapSmall) {
                Circle().fill(Racks.Tone.needsYou.color).frame(width: Racks.Chat.permissionDot, height: Racks.Chat.permissionDot)
                Text(asker ?? (perm.isQuestion ? "\(perm.agent) asks" : "Wants to run"))
                    .font(.system(size: Racks.TypeRole.sectionHeader.size, weight: .semibold))
                    .foregroundStyle(Racks.Tone.needsYou.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if count > 1 {
                    Text("+\(count - 1) more").racksFont(.caption).foregroundStyle(Racks.Tone.textTertiary.color)
                }
            }
            PermissionWhy(perm: perm)
            if perm.isQuestion {
                Text(perm.title).font(.callout).fixedSize(horizontal: false, vertical: true)
                QuestionChoices(perm: perm, answer: answer).controlSize(.large)
            } else {
                Text(perm.title)
                    .racksFont(.monoInline)
                    .foregroundStyle(Racks.Tone.textCode.color)
                    .lineLimit(8)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.vertical, Racks.Space.gap).padding(.horizontal, Racks.Space.gapLarge)
                    .background(Racks.Tone.bgPane.color, in: RoundedRectangle(cornerRadius: Racks.Chat.commandRadius, style: .continuous))
                    .accessibilityIdentifier("permission command")
                PhonePermissionChoices(perm: perm, answer: answer)
            }
        }
        .padding(Racks.Space.cardPadding)
        .background(Racks.Tone.surfaceCard.color, in: RoundedRectangle(cornerRadius: Racks.Radius.permissionCard, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: Racks.Radius.permissionCard, style: .continuous)
            .strokeBorder(Racks.Tone.permissionBorder.color, lineWidth: Racks.Chat.hairline))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("permission card")
        .onAppear {
            Log.info("permission card \(perm.id): reason=\(perm.reason ?? "-") decision=\(perm.decisionReason ?? "-") path=\(perm.blockedPath ?? "-") buttons=\(perm.options.map(\.name).joined(separator: ","))")
        }
    }
}

/// A request's choices for a thumb: Deny and a filled Allow, 44 pt tall and equal, and a ••• menu
/// holding every other allowance (Always allow), a button's width from Allow so a mis-tap on
/// Allow cannot grant a rule that lasts.
struct PhonePermissionChoices: View {
    let perm: PermInfo
    let answer: (PermInfo, String) -> Void

    var body: some View {
        let allow = PermissionKey.allow.option(in: perm)
        let rejects = perm.options.filter { $0.kind.hasPrefix("reject") }
        let more = perm.options.filter { !$0.kind.hasPrefix("reject") && $0.id != allow?.id }
        HStack(spacing: Racks.Space.gapSmall) {
            ForEach(rejects, id: \.id) { option in
                Button { answer(perm, option.id) } label: { choice(option.name, fill: .surfaceRaised) }
                    .buttonStyle(.plain)
            }
            if let allow {
                Button { answer(perm, allow.id) } label: { choice(allow.name, fill: .accent) }
                    .buttonStyle(.plain)
            }
            if !more.isEmpty {
                Menu {
                    ForEach(more, id: \.id) { option in
                        Button(option.name) { answer(perm, option.id) }
                    }
                } label: {
                    Image(systemName: "ellipsis").font(.system(size: Racks.Chat.smallIcon, weight: .semibold))
                        .foregroundStyle(Racks.Tone.textPrimary.color)
                        .frame(width: Racks.Space.hitTarget, height: Racks.Space.hitTarget)
                        .background(Racks.Tone.surfaceRaised.color, in: Circle())
                }
                .accessibilityLabel("More answers")
            }
        }
    }

    private func choice(_ name: String, fill: Racks.Tone) -> some View {
        Text(name)
            .font(.system(size: Racks.TypeRole.toolRow.size, weight: fill == .accent ? .semibold : .medium))
            .foregroundStyle(fill == .accent ? Racks.Tone.textOnAccent.color : Racks.Tone.textPrimary.color)
            .lineLimit(1)
            .frame(maxWidth: .infinity, minHeight: Racks.Space.hitTarget)
            .background(fill.color, in: Capsule())
            .contentShape(Capsule())
    }
}

/// The line under the conversation (HANDOFF.md §4.7): "Waiting on you" in orange while a request waits, then
/// "N running tasks" in accent, which opens the tasks. Draws nothing when neither holds.
struct StatusLine: View {
    let waiting: Bool
    let tasks: Int
    let openTasks: () -> Void

    var body: some View {
        if waiting || tasks > 0 {
            HStack(spacing: Racks.Space.gapSmall) {
                if waiting {
                    HStack(spacing: Racks.Chat.statusDotGap) {
                        Circle().fill(Racks.Tone.needsYou.color)
                        Circle().fill(Racks.Tone.needsYou.color).opacity(0.5)
                    }
                    .frame(width: Racks.Chat.statusDot * 2 + Racks.Chat.statusDotGap, height: Racks.Chat.statusDot)
                    .accessibilityHidden(true)
                    Text("Waiting on you").foregroundStyle(Racks.Tone.needsYou.color)
                }
                if waiting && tasks > 0 {
                    Text("·").foregroundStyle(Racks.Tone.textTertiary.color)
                }
                if tasks > 0 {
                    Button(action: openTasks) {
                        Text(tasks == 1 ? "1 running task" : "\(tasks) running tasks")
                            .foregroundStyle(Racks.Tone.accent.color)
                            .frame(minHeight: Racks.Space.hitTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("running tasks")
                }
                Spacer(minLength: 0)
            }
            .racksFont(.toolRow)
            .frame(height: Racks.Chat.statusLine)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("status line")
        }
    }
}

/// A dismissible status the daemon holds over the conversation.
private struct Notice: View {
    let text: String
    let dismiss: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: "info.circle").foregroundStyle(.secondary)
            Text(text).font(.footnote).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading)
            Button("Dismiss", systemImage: "xmark", action: dismiss).labelStyle(.iconOnly).buttonStyle(.borderless)
        }
        .padding(8)
        .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }
}

/// A transcript row's id as a sheet's item.
struct ToolRowID: Identifiable {
    let id: Int
}
