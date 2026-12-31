import SwiftUI
import WheelChat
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
    /// The header's back button (the spaces and sessions) and panes stack.
    /// Nil where the chat is embedded in another pane, which has no carousel to go back to.
    var back: (() -> Void)?
    var stack: PaneStackButton?
    @State private var keyboardUp = false
    @State private var tasksOpen = false
    /// The request whose sheet is open.
    @State private var requestShown: PermInfo?
    /// The pane's height, which a request's card takes its share of; less with the keyboard up.
    @State private var paneHeight: CGFloat = 0
    static let requestShare: CGFloat = 0.5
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
                        back: back, stack: stack)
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
            // Room for the floating view switch, so the first row can scroll clear of it.
            .safeAreaInset(edge: .top, spacing: 0) {
                if stack != nil, model.mirror(pane) == nil, model.kind(ofPane: pane).flatMap(model.otherView) != nil {
                    Color.clear.frame(height: Racks.Chat.headerControl + Racks.Space.gap)
                }
            }
            // While the keyboard is up, a tap or an up or down drag on the conversation hides it (design §8.1). A layer over
            // the transcript takes them: the list's own scroll and its rows never see a touch in the empty space under a
            // short conversation. A sideways drag is the pager's: hiding the keyboard under it would stop the page change,
            // which closes the keyboard itself.
            .overlay {
                if keyboardUp {
                    Color.clear
                        .contentShape(Rectangle())
                        .onTapGesture { hideKeyboard("tap") }
                        .gesture(VerticalDrag { hideKeyboard("drag") })
                        .accessibilityHidden(true)
                }
            }
            // Over the keyboard layer, so the first tap switches; a page's chat only, never a plugin's embed.
            .overlay(alignment: .topTrailing) {
                if stack != nil { ViewSwitchButton(model: model, pane: pane) }
            }
            .overlay { TaskFullView(chat: chat) { model.readTaskOutput(chat, task: $0) } }
            StatusLine(waiting: !asking.isEmpty)
                .padding(.horizontal, Racks.Space.chatSide)
            // The gap stands only between the two boxes: one that draws nothing takes no spacing.
            VStack(spacing: Racks.Chat.stepsGap) {
                if let steps = chat.footer?.stepList(busy: chat.isBusy) { StepRows(list: steps) }
                TaskRows(running: chat.footer?.tasks ?? [], finished: chat.footer?.finished ?? [], askedMs: chat.transcript.askedMs) { tasksOpen = true }
            }
            .padding(.horizontal, Racks.Space.bottomSide)
            if let notice = chat.notice {
                Notice(text: notice) { model.dismissNotice(chat) }
                    .padding([.horizontal, .top], 10)
            }
            if let perm = asking.first {
                PermissionCard(perm: perm, count: asking.count, answer: model.answer, mcp: perm.mcpCard(machine: model.serverName), logo: model.mcpLogo,
                               name: model.askerName(perm.agent),
                               asker: perm.agent == chat.name ? nil : "\(model.askerName(perm.agent)) \(perm.isQuestion ? "asks" : "wants to run")",
                               cap: paneHeight * Self.requestShare) { requestShown = perm }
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
                    : "Reply to \(model.paneTitle(pane))\(voiced ? "" : " or hold to talk")",
                draft: $chat.draft,
                // Why voice mode ended on its own shows here too.
                error: chat.error ?? (model.voicePane == pane ? model.voice.notice : nil),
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
                attach: model.canAttach ? tray.map { tray in { AttachmentMedia.addPasted($0, to: tray) } } : nil,
                focusRequest: chat.composerFocusRequest,
                harness: harness,
                skills: model.agents.first { $0.name == harness }?.skills ?? [],
                commands: chat.commands,
                mentions: ServerList.shared.mentions(on: model, pane: pane),
                busy: chat.isBusy,
                stop: { model.cancel(chat) },
                takeBack: { chat.takeBack() },
                awaitingPermission: !mine.isEmpty,
                accessory: AnyView(ModelButton(model: model, pane: pane, chat: chat, harness: harness)),
                dictation: showsDictation ? pane : nil,
                voice: showsVoice ? openVoice : nil,
                talking: talking,
                meter: AnyView(ContextButton(model: model, pane: pane, chat: chat))
            )
            .padding(.horizontal, Racks.Space.bottomSide)
            .padding(.top, Racks.Space.gap)
            .padding(.bottom, Racks.Space.gapSmall)
        }
        .background(Racks.Tone.bgPane.color)
        .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { paneHeight = $0 }
        // The Racks style is dark only (HANDOFF.md §1); the chat's system colours follow it.
        .environment(\.colorScheme, .dark)
        .requestSheet($requestShown, model: model)
        .sheet(isPresented: $tasksOpen) {
            TasksSheet(model: model, chat: chat) { tasksOpen = false }
        }
        .sheet(item: $toolRow) { row in
            ToolSheet(model: model, chat: chat, rowID: row.id) { toolRow = nil }
        }
        .alert("Download the voice models?", isPresented: askingForVoiceModels) {
            Button("Download") { Voice.shared.download() }
            Button("Cancel", role: .cancel) { model.voice.close() }
        } message: {
            Text("Voice mode listens and transcribes on this iPhone. Wheel downloads \(Voice.shared.modelsMissing.map { "\($0.name) (\($0.size), from \($0.source), into \($0.folder))" }.joined(separator: " and ")) once. Your voice never leaves the phone; only the text you send does.")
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

    /// Whether voice mode talks to this chat.
    private var voiced: Bool { model.voice.agent == chat.name && model.voice.isOn }

    private var askingForVoiceModels: Binding<Bool> {
        // Only the alert's buttons answer it: a dismissal that closed voice mode could run before Download did.
        Binding(get: { voiced && Voice.shared.phase == .asking }, set: { _ in })
    }

    /// What the composer shows of voice mode while it talks to this chat.
    private var talking: ComposerVoice? {
        guard voiced else { return nil }
        let voice = Voice.shared
        let face = VoiceFace.of(phase: voice.phase, muted: voice.muted)
        // Words spoken over a reply show while it still plays.
        let color: Color = switch face {
        case .speaking: .cyan
        case .listening: .blue
        case .thinking, .muted: .gray
        }
        // Muted, the waveform lies flat: nothing is being heard.
        var words = voice.live
        if voice.muted { words.levels = [] }
        return ComposerVoice(words: words, color: color, ripple: face == .thinking && voice.live.open.isEmpty,
                             state: voice.problem ?? model.voice.word(face, phase: voice.phase), muted: voice.muted,
                             interrupt: { voice.interrupt() }, mute: { voice.setMuted(!voice.muted) },
                             end: { model.voice.close() })
    }

    /// Voice mode for this chat; nil where wheeld does not offer it.
    private var openVoice: (() -> Void)? {
        model.voiceOffered ? { model.openVoice(chat, pane: pane) } : nil
    }

    private func hideKeyboard(_ how: String) {
        guard keyboardUp else { return }
        keyboardUp = false
        let hidden = UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        Log.info("transcript \(how): keyboard \(hidden ? "hidden" : "was not up")")
    }
}

/// A drag that begins only up or down. A sideways one is never recognised, so the pager around the chat has it: a
/// SwiftUI `DragGesture` takes it from the pager whatever it then does with it.
private struct VerticalDrag: UIGestureRecognizerRepresentable {
    let began: () -> Void

    func makeUIGestureRecognizer(context: Context) -> UIPanGestureRecognizer {
        let pan = UIPanGestureRecognizer()
        pan.delegate = context.coordinator
        return pan
    }

    func handleUIGestureRecognizerAction(_ pan: UIPanGestureRecognizer, context: Context) {
        if pan.state == .began { began() }
    }

    func makeCoordinator(converter: CoordinateSpaceConverter) -> Coordinator { Coordinator() }

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        func gestureRecognizerShouldBegin(_ recognizer: UIGestureRecognizer) -> Bool {
            guard let pan = recognizer as? UIPanGestureRecognizer else { return true }
            let velocity = pan.velocity(in: pan.view)
            return abs(velocity.y) > abs(velocity.x)
        }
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
    /// An MCP call's card and where its logo comes from.
    var mcp: McpCard? = nil
    var logo: (String) async -> UIImage? = { _ in nil }
    /// The asking agent's pane name.
    let name: String
    /// Who is asking, when the asker is not an agent: a web pane's refresh command.
    var asker: String?
    /// How tall the request may stand before it scrolls.
    let cap: CGFloat
    /// Opens the asker's pane from the card's title; nil on the asker's own page.
    var open: (() -> Void)?
    /// Opens the request over the whole screen.
    let expand: () -> Void

    private var heading: some View {
        Group {
            if open != nil {
                // Off the asker's page the title names it, and a long name gives up its tail, never the verb.
                HStack(spacing: 4) {
                    Text(name).lineLimit(1)
                    Text(mcp.map { $0.heading.prefix(1).lowercased() + $0.heading.dropFirst() } ?? (perm.isQuestion ? "asks" : "wants to run"))
                        .lineLimit(1).layoutPriority(1)
                }
            } else {
                Text(asker.map { mcp == nil ? $0 : "\(name) \(mcp!.heading.prefix(1).lowercased() + mcp!.heading.dropFirst())" } ?? mcp?.heading ?? (perm.isQuestion ? "\(name) asks" : "Wants to run"))
            }
        }
        .font(.system(size: Racks.TypeRole.sectionHeader.size, weight: .semibold))
        .foregroundStyle(Racks.Tone.needsYou.color)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Racks.Space.gap) {
            HStack(spacing: Racks.Space.gapSmall) {
                Circle().fill(Racks.Tone.needsYou.color).frame(width: Racks.Chat.permissionDot, height: Racks.Chat.permissionDot)
                if let open {
                    Button(action: open) { heading.frame(minHeight: Racks.Space.hitTarget).contentShape(Rectangle()) }
                        .buttonStyle(.plain)
                        .padding(.vertical, -Racks.Space.hitTarget / 4)
                        .accessibilityIdentifier("permission open")
                } else {
                    heading
                }
                if count > 1 {
                    Text("+\(count - 1) more").racksFont(.caption).foregroundStyle(Racks.Tone.textTertiary.color)
                }
                Button(action: expand) {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(.system(size: Racks.Chat.smallIcon, weight: .semibold))
                        .foregroundStyle(Racks.Tone.textSecondary.color)
                        .frame(width: Racks.Space.hitTarget, height: Racks.Space.hitTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .padding(.vertical, -Racks.Space.hitTarget / 4)
                .accessibilityLabel("Show the whole request")
                .accessibilityIdentifier("permission expand")
            }
            CappedScroll(cap: cap) {
                VStack(alignment: .leading, spacing: Racks.Space.gap) {
                    PermissionWhy(perm: perm)
                    if perm.isQuestion {
                        Text(perm.title).font(.callout).fixedSize(horizontal: false, vertical: true)
                        QuestionChoices(perm: perm, answer: answer).controlSize(.large)
                    } else if let mcp {
                        McpRequestView(card: mcp, logo: logo)
                    } else {
                        RequestText(perm: perm, fill: .bgPane)
                    }
                }
            }
            if !perm.isQuestion {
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
            Log.info("permission card \(perm.id): cap=\(Int(cap)) trigger=\(RequestSheet.triggerLine(perm) ?? "-") reason=\(perm.reason ?? "-") decision=\(perm.decisionReason ?? "-") path=\(perm.blockedPath ?? "-") buttons=\(perm.options.map(\.name).joined(separator: ","))")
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

/// The line under the conversation (HANDOFF.md §4.7): "Waiting on you" in orange while a request waits. Draws
/// nothing otherwise.
struct StatusLine: View {
    let waiting: Bool

    var body: some View {
        if waiting {
            HStack(spacing: Racks.Space.gapSmall) {
                HStack(spacing: Racks.Chat.statusDotGap) {
                    Circle().fill(Racks.Tone.needsYou.color)
                    Circle().fill(Racks.Tone.needsYou.color).opacity(0.5)
                }
                .frame(width: Racks.Chat.statusDot * 2 + Racks.Chat.statusDotGap, height: Racks.Chat.statusDot)
                .accessibilityHidden(true)
                Text("Waiting on you").foregroundStyle(Racks.Tone.needsYou.color)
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
