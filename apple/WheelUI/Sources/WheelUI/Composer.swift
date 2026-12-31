import SwiftUI
import WheelChat
import WheelKit

// MARK: - Composer

/// The composer every chat shares (ADR-0002): Return sends, Shift-Return adds a line, the
/// paperclip inserts file paths (or, where the files are not on the agent's machine, opens the
/// platform's attach menu and shows each upload as a chip above the text), and the agent's skill prefix (`/` for Claude, `$` for Codex) opens
/// a fuzzy list of its skills that the arrow keys, Tab and Return drive. It knows nothing about who it talks
/// to: the caller owns the draft and supplies the send action, which clears the draft once the
/// message goes out.
public struct Composer: View {
    let placeholder: String
    @Binding var draft: String
    let error: String?
    let enabled: Bool
    let send: () -> Void
    /// The platform's file picker; returns the chosen paths, which go into the draft. For a
    /// platform whose files are on the machine the agent runs on.
    let pickFiles: (() -> [String])?
    /// The attach control for a platform whose files must be uploaded first; shown in place of
    /// the paperclip `pickFiles` draws. Nil with no `pickFiles` shows no attach control.
    var attachMenu: AnyView?
    /// Files on their way to, or stored on, the agent's machine. Send waits until every one is
    /// ready, and a message of attachments alone may go with no text.
    var attachments: [ComposerAttachment] = []
    var removeAttachment: (ComposerAttachment.ID) -> Void = { _ in }
    var retryAttachment: (ComposerAttachment.ID) -> Void = { _ in }
    /// Takes what the person drops on the composer or pastes into it, and the files the paperclip
    /// picked. Nil leaves drops and pastes to the text box.
    var attach: (([ComposerDrop]) -> Void)?
    /// Called when the text box takes keyboard focus, however it got it (a click, Tab).
    var onFocus: () -> Void = {}
    /// Changes when the caller wants the keyboard in the text box.
    var focusRequest = 0
    /// The agent's harness (`claude`, `codex`), its skills and the commands its session said it
    /// accepts; `wheel-chat` decides from them what the picker offers. No harness, no picker.
    var harness: String?
    var skills: [SkillInfo] = []
    var commands: Set<String>?
    /// The panes `@` offers; nil opens no `@` list.
    var mentions: PaneMentions?
    /// Whether a turn is running. With nothing typed, the send button becomes Stop and Escape stops
    /// the turn; with a draft, send queues the message behind the turn.
    var busy = false
    var stop: () -> Void = {}
    /// Control-Return with a draft while a turn runs: send the message and have the agent take it
    /// up now, interrupting the turn.
    var sendNow: () -> Void = {}
    /// Takes back the message the agent has not answered, returning false when there is none. Escape
    /// and Up call it while nothing is typed.
    var takeBack: () -> Bool = { false }
    /// Set while a permission request waits on this conversation: Return with nothing typed allows
    /// it and Escape denies it. Returns whether the request took the key.
    var permissionKey: ((PermissionKey) -> Bool)?
    /// A permission request waits on this conversation: the action button hides, since the card above answers it.
    var awaitingPermission = false
    /// The pane's own control for the row, drawn right of the +: the phone's model pill.
    var accessory: AnyView?
    /// The conversation dictation writes into, on the phone; nil draws no microphone.
    var dictation: String?
    /// Opens voice mode for this conversation, from the action button when nothing is typed and no turn runs; nil
    /// leaves a dimmed Send there.
    var voice: (() -> Void)?
    /// Voice mode talking to this conversation, which the composer shows until it ends; nil otherwise.
    var talking: ComposerVoice?
    /// The pane's own reading for the row, drawn left of the microphone: the phone's context ring.
    var meter: AnyView?

    public init(
        placeholder: String,
        draft: Binding<String>,
        error: String?,
        enabled: Bool,
        send: @escaping () -> Void,
        pickFiles: (() -> [String])? = nil,
        attachMenu: AnyView? = nil,
        attachments: [ComposerAttachment] = [],
        removeAttachment: @escaping (ComposerAttachment.ID) -> Void = { _ in },
        retryAttachment: @escaping (ComposerAttachment.ID) -> Void = { _ in },
        attach: (([ComposerDrop]) -> Void)? = nil,
        onFocus: @escaping () -> Void = {},
        focusRequest: Int = 0,
        harness: String? = nil,
        skills: [SkillInfo] = [],
        commands: Set<String>? = nil,
        mentions: PaneMentions? = nil,
        busy: Bool = false,
        stop: @escaping () -> Void = {},
        sendNow: @escaping () -> Void = {},
        takeBack: @escaping () -> Bool = { false },
        permissionKey: ((PermissionKey) -> Bool)? = nil,
        awaitingPermission: Bool = false,
        accessory: AnyView? = nil,
        dictation: String? = nil,
        voice: (() -> Void)? = nil,
        talking: ComposerVoice? = nil,
        meter: AnyView? = nil
    ) {
        self.meter = meter
        self.voice = voice
        self.talking = talking
        self.accessory = accessory
        self.dictation = dictation
        self.takeBack = takeBack
        self.permissionKey = permissionKey
        self.awaitingPermission = awaitingPermission
        self.busy = busy
        self.stop = stop
        self.sendNow = sendNow
        self.harness = harness
        self.skills = skills
        self.commands = commands
        self.mentions = mentions
        self.placeholder = placeholder
        self._draft = draft
        self.error = error
        self.enabled = enabled
        self.send = send
        self.pickFiles = pickFiles
        self.attachMenu = attachMenu
        self.attachments = attachments
        self.removeAttachment = removeAttachment
        self.retryAttachment = retryAttachment
        self.attach = attach
        self.onFocus = onFocus
        self.focusRequest = focusRequest
    }

    #if os(iOS)
    @State private var focused = false
    @State private var field = ComposerField()
    #else
    @FocusState private var focused: Bool
    #endif

    @State private var highlighted = 0
    /// Whether the arrow keys chose the highlighted row. Return sends the draft as typed until
    /// they have, so a built-in such as `/clear` is never swapped for a skill; Tab always accepts.
    @State private var chosen = false
    /// A draft the person closed the list on with Escape; the list stays shut until it changes.
    @State private var dismissedDraft: String?

    /// The commands the draft's command name so far matches, best first; empty when no picker is open.
    private var matches: [Command] {
        guard let harness, dismissedDraft != draft, commandTyped(harness: harness, draft: draft) else { return [] }
        return commandMatches(harness: harness, draft: draft,
                              skills: skills.map { Command(name: $0.name, description: $0.description) },
                              acceptedNames: commands.map(Array.init))
    }

    /// The panes the draft's `@` words match, best first (empty rows for "No match"); nil while no list is open.
    private var mentioned: (panes: [PaneEntry], rows: [MentionRow])? {
        guard let mentions, dismissedDraft != draft, mentionTyped(draft: draft) else { return nil }
        let panes = mentions.panes()
        return mentionList(draft: draft, panes: panes, hereServer: mentions.server, hereSpace: mentions.space).map { (panes, $0) }
    }

    #if os(iOS)
    /// One line with UITextView's 8 pt insets above and below it, so a single line never scrolls under the placeholder.
    private static let fieldHeight: CGFloat = 38
    #else
    private static let fieldHeight: CGFloat = 20
    #endif

    /// On the phone a composer nobody is writing in is one row: +, the placeholder, the mic and the action button.
    private var collapsed: Bool {
        #if os(iOS)
        !focused && draft.isEmpty && attachments.isEmpty && error == nil && dictationNote == nil && !dictating && talking == nil
        #else
        false
        #endif
    }

    /// Whether dictation, in any composer, has the microphone: voice mode waits it out.
    private var micHeld: Bool {
        #if os(iOS)
        Dictation.shared.holdsMic
        #else
        false
        #endif
    }

    /// Whether this composer's words are still being heard: nothing is sent until they are its draft's.
    private var dictating: Bool {
        #if os(iOS)
        let d = Dictation.shared
        return dictation != nil && d.owner == dictation && (d.phase == .recording || d.phase == .transcribing)
        #else
        false
        #endif
    }

    /// The refusal, else voice mode's row, else what dictation is doing.
    private func errorText(_ error: String) -> some View {
        Text(error).font(ChatFont.meta).foregroundStyle(Racks.Tone.stopped.color)
    }

    /// The button row's words. The phone's row has no room to say why something failed, so its error has a line above.
    @ViewBuilder private var statusLine: some View {
        #if os(macOS)
        let rowError = error
        #else
        let rowError: String? = nil
        #endif
        if let rowError {
            errorText(rowError).lineLimit(2)
        } else if let talking {
            talking.row
        } else if let note = dictationNote {
            Text(note).font(ChatFont.meta).foregroundStyle(Racks.Tone.textSecondary.color).lineLimit(2)
        }
    }

    /// Whether words being heard stand in the draft's place.
    private var covered: Bool { dictating || talking?.heard == true }

    #if os(iOS)
    /// `draft` and the words heard so far, the ones that may still change in grey, its end kept in view.
    private func heardText(_ live: LiveWords, after draft: String) -> some View {
        let words = live.shown(after: draft)
        var open = AttributedString(words.open)
        open.foregroundColor = Racks.Tone.textTertiary.color
        var text = AttributedString(words.settled) + open
        if text.characters.isEmpty {
            text = AttributedString(placeholder)
            text.foregroundColor = Racks.Tone.textTertiary.color
        }
        return ViewThatFits(in: .vertical) {
            Text(text).fixedSize(horizontal: false, vertical: true)
            ScrollView { Text(text).frame(maxWidth: .infinity, alignment: .leading) }.defaultScrollAnchor(.bottom)
        }
        .font(ChatFont.body)
        .frame(maxWidth: .infinity, minHeight: Self.fieldHeight - 16, maxHeight: 104, alignment: .topLeading)
        .accessibilityIdentifier("dictation words")
        .fixedSize(horizontal: false, vertical: true)
        .padding(.horizontal, 5)
        .padding(.vertical, 8)
    }

    /// The button row's room while recording: the level, the time and Cancel.
    private var dictationRow: some View {
        let live = Dictation.shared.live
        return HStack(spacing: Racks.Space.gapSmall) {
            VoiceWaveform(levels: live.levels, color: Racks.Tone.textPrimary.color)
            Text(Duration.seconds(Int(live.seconds)).formatted(.time(pattern: .minuteSecond)))
                .font(ChatFont.meta).monospacedDigit().foregroundStyle(Racks.Tone.textSecondary.color)
                .fixedSize()
            Button { Dictation.shared.cancel() } label: { Image(systemName: "xmark").composerRound() }
                .buttonStyle(.chat("composer", "Cancel dictation"))
                .accessibilityLabel("Cancel dictation")
        }
    }
    #endif

    private func takeKeyboard() {
        #if os(iOS)
        field.focus()
        #else
        focused = true
        #endif
    }

    private func dropKeyboard() {
        #if os(iOS)
        field.blur()
        #else
        focused = false
        #endif
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: Racks.Space.gapLarge) {
            let matches = matches
            if let mentions, let found = mentioned {
                if found.rows.isEmpty {
                    Text("No match").font(ChatFont.body).foregroundStyle(.secondary).padding(.horizontal, 6)
                        .accessibilityIdentifier("mention none")
                } else {
                    PickList(ids: found.rows.map { "mention \(found.panes[Int($0.index)].serverId)/\(found.panes[Int($0.index)].pane)" },
                             highlighted: min(highlighted, found.rows.count - 1), hint: "Mention this pane",
                             pick: { mention(found.panes[Int(found.rows[$0].index)]) }) { index in
                        MentionRowView(mentions: mentions, entry: found.panes[Int(found.rows[index].index)], row: found.rows[index])
                    }
                    .onAppear { UILog.info("composer: mention list open matches=\(found.rows.count)") }
                }
            } else if !matches.isEmpty, let prefix = harness.flatMap({ commandPrefix(harness: $0) }) {
                PickList(ids: matches.map { "command \($0.name)" }, highlighted: min(highlighted, matches.count - 1),
                         hint: "Insert this skill", pick: { accept(matches[$0]) }) { index in
                    HStack(spacing: 8) {
                        Text("\(prefix)\(matches[index].name)").font(ChatFont.body).fontWeight(.medium)
                            .lineLimit(1).truncationMode(.middle).layoutPriority(1)
                        Text(matches[index].description).font(ChatFont.meta).foregroundStyle(.secondary).lineLimit(1)
                        Spacer(minLength: 0)
                    }
                }
                .onAppear { UILog.info("composer: command list open harness=\(harness ?? "-") matches=\(matches.count)") }
            }
            if !attachments.isEmpty {
                AttachmentChips(attachments: attachments, remove: removeAttachment, retry: retryAttachment)
            }
            #if os(iOS)
            if let error {
                errorText(error).fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 5).accessibilityIdentifier("composer error")
            }
            #endif
            // One view per place, the same in both shapes: a control that moved in the tree would drop the sheet it holds open.
            ComposerRows(collapsed: collapsed) {
                ZStack(alignment: .topLeading) {
                    #if os(iOS)
                    if dictating { heardText(Dictation.shared.live, after: draft) }
                    else if let talking, talking.heard { heardText(talking.words, after: "") }
                    #endif
                    if draft.isEmpty && !covered {
                        Text(placeholder)
                            .font(ChatFont.body)
                            .foregroundStyle(Racks.Tone.textTertiary.color)
                            .lineLimit(1)
                            .padding(.horizontal, 5)
                            #if os(iOS)
                            // UITextView sets typed text 8 pt down (its default textContainerInset); NSTextView sets none.
                            .padding(.top, 8)
                            #endif
                            .allowsHitTesting(false)
                    }
                    #if os(iOS)
                    LinkTextView(text: $draft, focused: $focused, field: field,
                                 heights: Self.fieldHeight...120, key: take, attach: attach)
                        .onChange(of: focused) { _, now in
                            UILog.info("composer: keyboard \(now ? "up" : "down")")
                            if now { onFocus() }
                        }
                        // Kept, with its keyboard, under the words being heard.
                        .opacity(covered ? 0 : 1)
                        .frame(height: covered ? 0 : nil)
                        .clipped()
                        .onChange(of: focusRequest) { takeKeyboard() }
                        .onChange(of: draft) {
                            highlighted = 0
                            chosen = false
                        }
                    #else
                    TextEditor(text: $draft)
                        .font(ChatFont.body)
                        .scrollContentBackground(.hidden)
                        .scrollIndicators(.never)
                        .frame(minHeight: Self.fieldHeight, maxHeight: 120)
                        .fixedSize(horizontal: false, vertical: true)
                        .focused($focused)
                        .modifier(TextTakesNoDrops(off: attach != nil, focused: focused))
                        .onChange(of: focused) { _, now in
                            UILog.info("composer: keyboard \(now ? "up" : "down")")
                            if now { onFocus() }
                        }
                        .onChange(of: focusRequest) { focused = true }
                        .onChange(of: draft) {
                            highlighted = 0
                            chosen = false
                        }
                        .onKeyPress(.downArrow, phases: [.down, .repeat]) { _ in take(.down) ? .handled : .ignored }
                        .onKeyPress(.upArrow, phases: [.down, .repeat]) { _ in take(.up) ? .handled : .ignored }
                        .onKeyPress(.tab, phases: .down) { _ in take(.tab) ? .handled : .ignored }
                        .onKeyPress(.escape, phases: .down) { _ in take(.escape) ? .handled : .ignored }
                        .onKeyPress(.return, phases: .down) { press in
                            take(press.modifiers.contains(.shift) ? .shiftEnter : press.modifiers.contains(.control) ? .controlEnter : .enter)
                                ? .handled : .ignored
                        }
                    #endif
                }
                ZStack {
                    if let attachMenu {
                        attachMenu.environment(\.composerBlur, ComposerBlur { dropKeyboard() })
                    } else if let pickFiles {
                        Button {
                            let paths = pickFiles()
                            guard !paths.isEmpty else { return }
                            if let attach {
                                attach(paths.map { .file(URL(fileURLWithPath: $0)) })
                            } else {
                                insert(paths.joined(separator: " ") + " ")
                            }
                        } label: {
                            Image(systemName: "plus").composerRound()
                        }
                        .buttonStyle(.chat("composer", "Attach a file"))
                        .accessibilityLabel("Attach")
                    }
                }
                ZStack {
                    if let accessory { accessory }
                }
                #if os(iOS)
                // The waveform takes the pill's room; kept in the tree so the sheet it holds stays open.
                .frame(width: dictating || talking != nil ? 0 : nil)
                .clipped()
                .opacity(dictating || talking != nil ? 0 : 1)
                .accessibilityHidden(dictating || talking != nil)
                #endif
                .expandedOnly(!collapsed)
                ZStack(alignment: .leading) {
                    #if os(iOS)
                    if dictating && Dictation.shared.phase == .recording { dictationRow } else { statusLine }
                    #else
                    statusLine
                    #endif
                }
                ZStack {
                    if let meter, talking == nil { meter }
                }
                .expandedOnly(!collapsed)
                ZStack {
                    #if os(iOS)
                    if talking == nil, let dictation { DictateButton(owner: dictation) }
                    #endif
                }
                if let talking {
                    // Stop and Send come and go left of Mute, so Mute and X never move under a finger.
                    HStack(spacing: Racks.Space.gapSmall) {
                        if roundButton == .stop || hasContent { actionButton }
                        talking.muteButton
                        talking.endButton
                    }
                } else {
                    actionButton
                        // Neither Send nor voice mode can be used until dictation ends.
                        .opacity((dictating && roundButton != .stop) || (roundButton == .voice && micHeld) ? 0.4 : 1)
                }
            }
        }
        .padding(.top, collapsed ? Racks.Chat.composerInset : Racks.Chat.composerTop)
        .padding([.horizontal, .bottom], Racks.Chat.composerInset)
        .background(Racks.Tone.surfaceCard.color, in: RoundedRectangle(cornerRadius: Racks.Radius.composer, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: Racks.Radius.composer, style: .continuous)
                .strokeBorder(focused ? Racks.Tone.lineDivider.color : Racks.Tone.lineHairline.color)
        )
        .contentShape(Rectangle())
        .onTapGesture { takeKeyboard() }
        .modifier(AttachDrops(attach: attach))
        .onChange(of: draft, initial: true) {
            if let mentions, let collapsed = PaneChipDrafts.shared.collapse(draft, mentions: mentions) { draft = collapsed }
        }
        .animation(.snappy(duration: 0.2), value: collapsed)
        #if os(iOS)
        .onChange(of: Dictation.shared.heard) { _, heard in
            guard let heard, heard.owner == dictation else { return }
            insert(heard.text)
        }
        .alert("Download the speech model?", isPresented: asking) {
            Button("Download") { Dictation.shared.download() }
            Button("Cancel", role: .cancel) { Dictation.shared.cancel() }
        } message: {
            Text("Dictation turns your voice into text on this iPhone. Wheel downloads \(Dictation.shared.missing.joined(separator: " and ")) once, into \(Dictation.modelFolder.deletingLastPathComponent().path). Your voice never leaves the phone; only the text you send does.")
        }
        .task { if dictation != nil { Dictation.shared.prepare() } }
        #endif
    }

    #if os(iOS)
    /// The prompt naming the model, shown while this conversation's tap waits on it.
    private var asking: Binding<Bool> {
        Binding(get: { dictation != nil && Dictation.shared.phase == .asking && Dictation.shared.owner == dictation },
                set: { if !$0, Dictation.shared.phase == .asking { Dictation.shared.cancel() } })
    }

    /// What dictation is doing for this conversation, under the text.
    private var dictationNote: String? {
        let d = Dictation.shared
        guard let dictation else { return nil }
        if d.owner == dictation {
            switch d.phase {
            case .downloading(let done): return "Downloading \(d.fetching), \(Int(done * 100))%"
            case .transcribing: return "Transcribing…"
            default: return nil
            }
        }
        return d.problemOwner == dictation ? d.problem : nil
    }
    #else
    private var dictationNote: String? { nil }
    #endif

    private var draftIsEmpty: Bool {
        draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// Whether there is anything to send: text, or attachments alone.
    private var hasContent: Bool { !draftIsEmpty || !attachments.isEmpty }

    private var attachmentsReady: Bool {
        attachments.allSatisfy { $0.state == .ready }
    }

    private var roundButton: ComposerRoundButton? {
        ComposerRoundButton.of(busy: busy, hasContent: hasContent && !dictating, voice: voice != nil, permission: awaitingPermission)
    }

    /// The row's last control: Stop, Send or Voice; its 40-point slot stays empty while a permission waits.
    @ViewBuilder private var actionButton: some View {
        switch roundButton {
        case .stop:
            Button(action: stop) { Image(systemName: "stop.fill").composerRound() }
                .buttonStyle(.chat("composer", "Stop the current turn"))
                .help("Stop the current turn (Esc)")
                .accessibilityLabel("Stop")
                .accessibilityIdentifier("composer stop")
                .disabled(!enabled)
        case .send:
            Button(action: submit) { Image(systemName: "arrow.up").composerRound(fill: canSend ? Racks.Tone.accent : Racks.Tone.surfaceRaised) }
                .buttonStyle(.chat("composer", "Send the message"))
                .disabled(!canSend)
                .help(busy ? "Send now: the agent takes it up after the tool call it is on. Control-Return interrupts the turn and sends it first." : "Send")
                .accessibilityLabel("Send")
                .accessibilityIdentifier("composer send")
        case .voice:
            Button { voice?() } label: { Image(systemName: "waveform").composerRound() }
                .buttonStyle(.chat("composer", "Voice mode"))
                .disabled(!enabled || micHeld)
                .accessibilityLabel("Voice mode")
                .accessibilityIdentifier("voice mode")
        case nil:
            Color.clear.frame(width: Racks.Chat.composerButton, height: Racks.Chat.composerButton)
                .accessibilityHidden(true)
        }
    }

    private var canSend: Bool { enabled && hasContent && attachmentsReady && !dictating }

    /// A hardware key in the composer's text; false leaves it to the text.
    private func take(_ key: ComposerKey) -> Bool {
        let found = mentioned
        let count = found.map { $0.rows.count } ?? matches.count
        // While the `@` list shows panes, Tab and Return take the highlighted one; Return never sends.
        if let found, !found.rows.isEmpty, key == .tab || key == .enter {
            mention(found.panes[Int(found.rows[min(highlighted, found.rows.count - 1)].index)])
            return true
        }
        switch key {
        case .down:
            guard count > 0 else { return false }
            highlighted = (min(highlighted, count - 1) + 1) % count
            chosen = true
            return true
        case .up:
            guard count > 0 else { return enabled && draftIsEmpty && takeBack() }
            highlighted = (min(highlighted, count - 1) + count - 1) % count
            chosen = true
            return true
        case .tab:
            return acceptHighlighted() == .handled
        case .escape:
            // The `@` list is open with no match too: Esc shuts it before it reaches the turn.
            if count > 0 || found != nil {
                dismissedDraft = draft
                return true
            }
            if permissionKey?(.deny) == true { return true }
            guard enabled else { return false }
            if draftIsEmpty, takeBack() { return true }
            guard busy else { return false }
            stop()
            return true
        case .shiftEnter:
            return false
        case .enter, .controlEnter, .commandEnter:
            if key == .enter, draft.allSatisfy(\.isWhitespace), attachments.isEmpty, permissionKey?(.allow) == true { return true }
            if chosen, acceptHighlighted() == .handled { return true }
            if key == .controlEnter, busy {
                if hasContent, attachmentsReady { sendNow() }
                return true
            }
            submit()
            return true
        }
    }

    /// The one send path for Return and the button.
    private func submit() {
        guard hasContent, attachmentsReady, !dictating else { return }
        send()
    }

    /// Replace the skill being typed with the highlighted match, or leave the key alone when no
    /// list is open.
    private func acceptHighlighted() -> KeyPress.Result {
        let matches = matches
        guard !matches.isEmpty else { return .ignored }
        accept(matches[min(highlighted, matches.count - 1)])
        return .handled
    }

    /// `pane` replaces the `@` words as a chip.
    private func mention(_ pane: PaneEntry) {
        guard let mentions else { return }
        let tag = PaneChipDrafts.shared.add(pane.chip, kind: pane.kind, server: mentions.server, tile: mentions.image(pane))
        UILog.info("composer: mention \(pane.serverName)/\(pane.pane)")
        draft = mentionAccepted(draft: draft, tag: tag)
    }

    private func accept(_ command: Command) {
        guard let harness else { return }
        UILog.info("composer: command \(command.name)")
        draft = commandAccepted(harness: harness, draft: draft, command: command)
    }

    private func insert(_ text: String) {
        draft += (draft.isEmpty || draft.hasSuffix(" ") || draft.hasSuffix("\n") ? "" : " ") + text
    }
}

/// What the action button at the right of the composer's lower row is (HANDOFF.md §4.6): Stop while the agent works
/// and nothing is typed, Send with a draft, Voice when idle with nothing typed (a dimmed Send where voice mode is not
/// offered), and none while a permission request waits, which the card above the composer answers.
public enum ComposerRoundButton: Equatable, Sendable {
    case stop, send, voice

    public static func of(busy: Bool, hasContent: Bool, voice: Bool, permission: Bool) -> ComposerRoundButton? {
        if permission { return nil }
        if hasContent { return .send }
        if busy { return .stop }
        return voice ? .voice : .send
    }
}

/// The list over the composer's text (skills, or panes for `@`), best first, with the highlighted row
/// shaded. A click picks a row; the keys are the composer's.
private struct PickList<Row: View>: View {
    /// Each row's accessibility identifier, in order.
    let ids: [String]
    let highlighted: Int
    let hint: String
    let pick: (Int) -> Void
    @ViewBuilder let row: (Int) -> Row

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(ids.enumerated()), id: \.element) { index, id in
                        row(index)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 3)
                            #if os(iOS)
                            .frame(maxWidth: .infinity, minHeight: Racks.Space.hitTarget, alignment: .leading)
                            #else
                            .frame(maxWidth: .infinity, alignment: .leading)
                            #endif
                            .background(index == highlighted ? Color.accentColor.opacity(0.18) : .clear, in: RoundedRectangle(cornerRadius: 5))
                            .contentShape(Rectangle())
                            .onTapGesture { pick(index) }
                            .chatControl("skill", hint)
                            .accessibilityElement(children: .combine)
                            .accessibilityAddTraits(.isButton)
                            .accessibilityIdentifier(id)
                            .id(id)
                    }
                }
            }
            .frame(maxHeight: 150)
            .fixedSize(horizontal: false, vertical: true)
            // A new set of matches starts at its best one, wherever the last was scrolled to.
            .onChange(of: ids) { _, ids in
                if let first = ids.first { proxy.scrollTo(first, anchor: .top) }
            }
            .onChange(of: highlighted) { _, now in
                if ids.indices.contains(now) { proxy.scrollTo(ids[now]) }
            }
        }
    }
}

/// Something the person gave the composer to attach: a file where it is, or a picture on the
/// clipboard that is still to be read.
public enum ComposerDrop {
    case file(URL)
    case pasted(NSItemProvider)
}

/// The message a draft and its attachments' paths make: the text, then each path in backticks on
/// its own line, since a path may hold a space and the backticks keep it one path.
public func composerMessage(typed: String, paths: [String]) -> String {
    let listed = paths.map { "`\($0)`" }.joined(separator: "\n")
    return [typed.trimmingCharacters(in: .whitespacesAndNewlines), listed].filter { !$0.isEmpty }.joined(separator: "\n\n")
}

#if os(macOS)
/// Files dropped on the composer, handed to `attach`. The text box would take a dropped file as its
/// path in text, so its own drag registration goes and the drop reaches the composer.
private struct AttachDrops: ViewModifier {
    let attach: (([ComposerDrop]) -> Void)?

    func body(content: Content) -> some View {
        if let attach {
            content
                .dropDestination(for: URL.self) { urls, _ in
                    let files = urls.filter(\.isFileURL)
                    guard !files.isEmpty else { return false }
                    attach(files.map { .file($0) })
                    return true
                }
        } else {
            content
        }
    }
}

private struct TextTakesNoDrops: ViewModifier {
    let off: Bool
    /// The text view registers for drags again when it takes the keyboard, so a change here makes
    /// the view below run again.
    let focused: Bool

    func body(content: Content) -> some View {
        if off { content.background(TextDropsOff(focused: focused)) } else { content }
    }
}

/// Takes the drag types off the text view that sits under this view, so a drop on the box goes to
/// the composer's `dropDestination` and not into the text.
private struct TextDropsOff: NSViewRepresentable {
    let focused: Bool

    func makeNSView(context: Context) -> NSView { NSView() }

    func updateNSView(_ view: NSView, context: Context) {
        // Once now and once after the text view has finished registering for its own drags.
        for delay in [0.0, 0.3] {
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak view] in
                guard let view, let root = view.window?.contentView else { return }
                let spot = view.convert(NSPoint(x: view.bounds.midX, y: view.bounds.midY), to: nil)
                Self.textViews(in: root).filter { $0.convert($0.bounds, to: nil).contains(spot) }.forEach { $0.unregisterDraggedTypes() }
            }
        }
    }

    private static func textViews(in view: NSView) -> [NSTextView] {
        (view as? NSTextView).map { [$0] } ?? view.subviews.flatMap(textViews(in:))
    }
}
#else
private struct AttachDrops: ViewModifier {
    let attach: (([ComposerDrop]) -> Void)?
    func body(content: Content) -> some View { content }
}

private struct TextTakesNoDrops: ViewModifier {
    let off: Bool
    let focused: Bool
    func body(content: Content) -> some View { content }
}
#endif

/// One file a composer holds for its next message: what the chip shows and where its upload is.
public struct ComposerAttachment: Identifiable, Equatable, Sendable {
    public enum State: Equatable, Sendable {
        /// On its way; the fraction sent when known.
        case uploading(Double?)
        case ready
        case failed(String)
    }

    public let id: UUID
    public var name: String
    /// The size, or a word on where the upload is.
    public var detail: String
    /// Encoded image bytes for the chip's thumbnail; nil shows a document icon.
    public var thumbnail: Data?
    public var state: State

    public init(id: UUID, name: String, detail: String, thumbnail: Data?, state: State) {
        self.id = id
        self.name = name
        self.detail = detail
        self.thumbnail = thumbnail
        self.state = state
    }
}

/// The attachments above the composer's text, wrapping onto new rows and scrolling past three: a
/// picture as a square, its name and size on a long press; any other file, and a failed one, as its
/// icon, name, size or progress. Each has a button that takes it out; a tap on a failed one tries
/// again.
private struct AttachmentChips: View {
    let attachments: [ComposerAttachment]
    let remove: (ComposerAttachment.ID) -> Void
    let retry: (ComposerAttachment.ID) -> Void
    @State private var height: CGFloat = 64

    private static let side: CGFloat = 64

    var body: some View {
        ScrollView {
            FlowLayout(spacing: 6, rowSpacing: 6) {
                ForEach(attachments) { item in
                    if item.thumbnail != nil, !failed(item) { picture(item) } else { chip(item) }
                }
            }
            .onGeometryChange(for: CGFloat.self, of: \.size.height) { height = $0 }
        }
        // Past three rows, half of the next shows, so a person sees there is more to scroll to.
        .frame(height: height > Self.side * 3 + 12 ? Self.side * 3.5 + 18 : height)
        .scrollIndicators(.never)
        .scrollBounceBehavior(.basedOnSize)
    }

    private func failed(_ item: ComposerAttachment) -> Bool {
        if case .failed = item.state { true } else { false }
    }

    private func picture(_ item: ComposerAttachment) -> some View {
        ZStack(alignment: .topTrailing) {
            ZStack {
                if let data = item.thumbnail, let image = PlatformImage(data: data) {
                    Image(platform: image).resizable().scaledToFill()
                }
                if ChatImages.isVideoTarget(item.name), item.state == .ready {
                    Image(systemName: "play.fill")
                        .foregroundStyle(.white)
                        .padding(7)
                        .background(.black.opacity(0.55), in: Circle())
                }
                progress(item)
            }
            .frame(width: Self.side, height: Self.side)
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
            .contextMenu {
                Text("\(item.name) · \(item.detail)")
                Button("Remove", systemImage: "xmark", role: .destructive) { remove(item.id) }
            }
            Button("Remove \(item.name)", systemImage: "xmark") { remove(item.id) }
                .labelStyle(.iconOnly)
                .buttonStyle(.plain)
                .font(ChatFont.meta)
                .frame(width: 20, height: 20)
                .background(Racks.Tone.surfaceCard.color, in: Circle())
                .padding(3)
        }
        .help("\(item.name) · \(item.detail)")
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(item.name), \(item.detail)")
    }

    @ViewBuilder private func progress(_ item: ComposerAttachment) -> some View {
        if case let .uploading(fraction) = item.state {
            Color.black.opacity(0.35)
            if let fraction {
                ProgressView(value: fraction).progressViewStyle(.circular).tint(.white).controlSize(.small)
            } else {
                ProgressView().tint(.white).controlSize(.small)
            }
        }
    }

    private func chip(_ item: ComposerAttachment) -> some View {
        let failed: String? = if case let .failed(why) = item.state { why } else { nil }
        return HStack(spacing: 6) {
            ZStack {
                if let data = item.thumbnail, let image = PlatformImage(data: data) {
                    Image(platform: image).resizable().scaledToFill()
                } else {
                    Image(systemName: "doc").foregroundStyle(.secondary)
                }
                progress(item)
            }
            .frame(width: 32, height: 32)
            .background(Color.primary.opacity(0.08))
            .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
            VStack(alignment: .leading, spacing: 1) {
                Text(item.name).font(ChatFont.meta).lineLimit(1).truncationMode(.middle)
                Text(failed ?? item.detail)
                    .font(ChatFont.meta)
                    .foregroundStyle(failed == nil ? AnyShapeStyle(.secondary) : AnyShapeStyle(.red))
                    .lineLimit(1)
            }
            .frame(maxWidth: 160, alignment: .leading)
            Button("Remove \(item.name)", systemImage: "xmark") { remove(item.id) }
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
                .font(ChatFont.meta)
                .foregroundStyle(.secondary)
        }
        .padding(.leading, 4)
        .padding(.trailing, 6)
        .padding(.vertical, 4)
        .background(
            (failed == nil ? Color.primary.opacity(0.08) : Color.red.opacity(0.12)),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
        .contentShape(Rectangle())
        .onTapGesture { if failed != nil { retry(item.id) } }
        .accessibilityElement(children: .combine)
    }
}

/// Lets go of the composer's keyboard: a menu the composer holds draws under the keyboard's window, so it calls this
/// when it opens.
public struct ComposerBlur: Sendable {
    let blur: @MainActor @Sendable () -> Void
    @MainActor public func callAsFunction() { blur() }
}

public extension EnvironmentValues {
    /// True for a control the closed composer keeps in the tree without showing.
    @Entry var composerControlHidden = false
}

private struct ComposerBlurKey: EnvironmentKey {
    static let defaultValue = ComposerBlur {}
}

extension EnvironmentValues {
    public var composerBlur: ComposerBlur {
        get { self[ComposerBlurKey.self] }
        set { self[ComposerBlurKey.self] = newValue }
    }
}

extension View {
    /// A round control in the composer's lower row (HANDOFF.md §4.6): the symbol at 16 points in a 40-point circle of
    /// `fill`, hit area 44 points tall, Apple's minimum target.
    public func composerRound(fill: Racks.Tone = .surfaceRaised) -> some View {
        font(.system(size: Racks.Chat.icon, weight: .semibold))
            .foregroundStyle(fill == .accent || fill == .stopped ? Racks.Tone.textOnAccent.color : Racks.Tone.textPrimary.color)
            .frame(width: Racks.Chat.composerButton, height: Racks.Chat.composerButton)
            .background(fill.color, in: Circle())
            .frame(height: Racks.Space.hitTarget)
            .contentShape(Rectangle())
    }
}

#if os(iOS)
/// The composer's microphone: tap to start dictating into `owner`'s draft, tap again to stop and
/// transcribe. The same size in every state, so nothing beside it moves.
private struct DictateButton: View {
    let owner: String

    var body: some View {
        let d = Dictation.shared
        let mine = d.owner == owner
        let recording = mine && d.phase == .recording
        let busy = mine && (d.phase == .transcribing || { if case .downloading = d.phase { true } else { false } }())
        let voicing = !recording && Voice.shared.owner != nil
        Button { d.toggle(for: owner) } label: {
            Image(systemName: recording ? "stop.fill" : "mic")
                .composerRound(fill: recording ? .stopped : .surfaceRaised)
        }
        .buttonStyle(.chat("composer", recording ? "Stop dictating" : "Dictate"))
        .accessibilityLabel(recording ? "Stop dictating" : "Dictate")
        .opacity(busy || voicing ? 0.4 : 1)
        .disabled(busy || voicing)
        .accessibilityHint(voicing ? "End voice mode first" : "")
        .accessibilityIdentifier("dictate")
    }
}
#endif

private extension View {
    /// Kept in the tree and given no room, so what it presents survives the composer closing to one row.
    func expandedOnly(_ shown: Bool) -> some View {
        // Hiding from outside leaves a button inside in the accessibility tree, so each one reads the flag and drops itself.
        opacity(shown ? 1 : 0).allowsHitTesting(shown).accessibilityHidden(!shown)
            .environment(\.composerControlHidden, !shown)
    }
}

/// The composer's field and controls, given in this order: field, attach, model pill, note, meter, mic, action.
/// Expanded, the field has a row of its own over the controls; collapsed, attach, field, mic and action share one.
private struct ComposerRows: Layout {
    let collapsed: Bool
    private let spacing = Racks.Space.gapSmall
    private let rowGap = Racks.Space.gapLarge

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? 320
        return CGSize(width: width, height: frames(width: width, subviews: subviews).height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for (view, frame) in zip(subviews, frames(width: bounds.width, subviews: subviews).frames) {
            view.place(at: CGPoint(x: bounds.minX + frame.midX, y: bounds.minY + frame.midY), anchor: .center,
                       proposal: ProposedViewSize(frame.size))
        }
    }

    private func frames(width: CGFloat, subviews: Subviews) -> (frames: [CGRect], height: CGFloat) {
        guard subviews.count == 7 else { return ([], 0) }
        var sizes = subviews.map { $0.sizeThatFits(.unspecified) }
        var frames = [CGRect](repeating: .zero, count: subviews.count)
        /// The room `index` takes with the space beside it; nothing for an empty place.
        func room(_ index: Int) -> CGFloat { sizes[index].width > 0 ? sizes[index].width + spacing : 0 }
        let leading = collapsed ? [1] : [1, 2]
        let trailing = collapsed ? [6, 5] : [6, 5, 4]
        if !collapsed {
            sizes[2] = subviews[2].sizeThatFits(ProposedViewSize(width: max(0, width - room(1) - room(4) - room(5) - room(6)), height: nil))
        }
        let taken = (leading + trailing).reduce(0) { $0 + room($1) }
        let middle = collapsed ? 0 : 3
        let free = max(0, width - taken)
        sizes[middle] = subviews[middle].sizeThatFits(ProposedViewSize(width: free, height: nil))
        sizes[middle].width = free
        let row = (leading + trailing + [middle]).map { sizes[$0].height }.max() ?? 0
        var top: CGFloat = 0
        if !collapsed {
            let field = subviews[0].sizeThatFits(ProposedViewSize(width: width, height: nil))
            frames[0] = CGRect(x: 0, y: 0, width: width, height: field.height)
            top = field.height + rowGap
        }
        var x: CGFloat = 0
        for index in leading + [middle] {
            frames[index] = CGRect(x: x, y: top + (row - sizes[index].height) / 2, width: sizes[index].width, height: sizes[index].height)
            x += index == middle ? sizes[index].width : room(index)
        }
        var right = width
        for index in trailing {
            frames[index] = CGRect(x: right - sizes[index].width, y: top + (row - sizes[index].height) / 2, width: sizes[index].width, height: sizes[index].height)
            right -= room(index)
        }
        return (frames, top + row)
    }
}
