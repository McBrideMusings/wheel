import SwiftUI
import Textual
#if canImport(AppKit)
import AppKit
#else
import UIKit
#endif
import WheelKit

/// What a row draws that the row itself does not hold, as a value: the transcript, which observes
/// the model and the chat, hands it down, and a row redraws when it changes rather than for every
/// change to the model.
public struct RowContext: Equatable {
    /// This agent's tool calls with a request waiting on a person.
    public var waiting: Set<String> = []
    /// Each waiting request's place in the queue by tool call, and how many wait in all.
    public var places: [String: Int] = [:]
    public var waitingCount = 0
    /// The agent is working on a turn.
    public var busy = false
    /// Rows and groups the person opened, by id.
    public var expanded: Set<Int> = []
    /// The files whose diff an edits card shows open (`AgentChat.diffKey`).
    public var openDiffs: Set<String> = []

    public init(waiting: Set<String> = [], places: [String: Int] = [:], waitingCount: Int = 0, busy: Bool = false, expanded: Set<Int> = [], openDiffs: Set<String> = []) {
        self.waiting = waiting
        self.places = places
        self.waitingCount = waitingCount
        self.busy = busy
        self.expanded = expanded
        self.openDiffs = openDiffs
    }

    func isWaiting(_ call: String?) -> Bool { call.map(waiting.contains) ?? false }
}

/// One laid-out entry: a row, or a group of tool calls.
struct ChatItemView: View {
    let chat: AgentChat
    let item: ChatItem
    /// The last part of a finished turn, which carries the turn's copy button.
    let copyable: Bool
    let context: RowContext

    @Environment(\.transcriptPlatform) private var platform

    var body: some View {
        content.background {
            if !item.isProse { platform.itemHighlight(item, chat) }
        }
    }

    @ViewBuilder private var content: some View {
        switch item {
        case let .row(row):
            TranscriptRowView(chat: chat, row: row, copyable: copyable, context: context)
        case let .tools(group):
            ToolGroupView(chat: chat, group: group, context: context)
        case let .work(group):
            ToolGroupView(turn: true, chat: chat, group: group, context: context)
        case let .edits(group):
            EditsCard(chat: chat, group: group, context: context)
        case let .live(live):
            LiveTurnView(live: live, context: context)
        }
    }
}

/// One row, observing its own `RowModel` so a chunk streamed into it redraws it and no other row.
struct TranscriptRowView: View {
    let chat: AgentChat
    @ObservedObject var row: RowModel
    let copyable: Bool
    let context: RowContext

    var body: some View {
        let _ = row.drew()
        let current = row.row
        RowView(chat: chat, row: current, copyable: copyable, context: context)
    }
}

extension TranscriptRow.Kind {
    /// The kind a view keeps: reply and thought text trimmed into a new string. SwiftUI holds the
    /// last value it drew, so a view holding the transcript's own string would make the next
    /// appended chunk copy the whole reply.
    public var displayed: TranscriptRow.Kind {
        switch self {
        // A ```suggestions block draws as chips above the composer, never in the reply.
        case let .agent(text): .agent(Self.trimmed(SuggestionsFence.split(text).prose))
        case let .thought(text): .thought(Self.trimmed(text))
        // The person's words alone: the inbox block wheeld attached is for the orchestrator, and its events show in Tasks.
        case let .user(text, queued): .user(InboxBlock.words(text), queued: queued)
        default: self
        }
    }

    private static func trimmed(_ text: String) -> String {
        let start = text.firstIndex { !$0.isWhitespace } ?? text.endIndex
        let end = text.lastIndex { !$0.isWhitespace }.map { text.index(after: $0) } ?? start
        return String(decoding: text.utf8[start..<end], as: UTF8.self)
    }
}

public struct RowView: View {
    @Environment(\.chatAppearance) private var look
    let chat: AgentChat
    let row: TranscriptRow
    let copyable: Bool
    let context: RowContext

    public init(chat: AgentChat, row: TranscriptRow, copyable: Bool, context: RowContext) {
        self.chat = chat
        self.row = row
        self.copyable = copyable
        self.context = context
    }

    public var body: some View {
        switch row.kind.displayed {
        case let .user(text, queued):
            UserMessage(chat: chat, row: row, text: text, queued: queued)
        case let .agent(text):
            AgentText(chat: chat, id: row.id, text: text, copyable: copyable)
        case let .thought(text):
            ReasoningLine(chat: chat, row: row, text: text, context: context)
        case let .tool(title, kind, status, content, detail):
            ToolLine(chat: chat, row: row, title: title, kind: kind, status: status, content: content, detail: detail, context: context)
        case let .plan(entries):
            VStack(alignment: .leading, spacing: 3) {
                ForEach(Array(entries.enumerated()), id: \.offset) { _, entry in
                    Label(entry.content, systemImage: entry.status == "completed" ? "checkmark.square" : "square")
                        .font(look.line)
                        .foregroundStyle(entry.status == "completed" ? .secondary : .primary)
                }
            }
        case let .mode(mode):
            Label("Mode: \(mode)", systemImage: "arrow.triangle.swap").font(look.meta).foregroundStyle(.secondary)
        case let .notice(text):
            Text(text).font(look.meta).foregroundStyle(.secondary)
        case let .error(text):
            Label(text, systemImage: "exclamationmark.triangle").font(look.line).foregroundStyle(.red)
        case let .card(card):
            CardRow(chat: chat, card: card)
        }
    }
}

/// The person's message, drawn by `chat.message.style` and `.align`, with its send time under it
/// when `chat.timestamps` is on.
extension PaneChip: @retroactive Identifiable {
    public var id: String { "\(serverId)/\(pane)" }
}

struct UserMessage: View {
    @Environment(\.chatLinks) private var links
    @State private var closedChip: PaneChip?
    @Environment(\.chatAppearance) private var look
    @Environment(\.colorScheme) private var colorScheme
    let chat: AgentChat
    @ObservedObject var queue: QueueState
    let row: TranscriptRow
    let text: String
    let queued: Bool

    init(chat: AgentChat, row: TranscriptRow, text: String, queued: Bool) {
        self.chat = chat
        self.queue = chat.queue
        self.row = row
        self.text = text
        self.queued = queued
    }

    var body: some View {
        let right = look.messageAlign == .right
        VStack(alignment: right ? .trailing : .leading, spacing: 2) {
            if look.messageStyle == .plain {
                Text("You").font(look.meta).fontWeight(.semibold).foregroundStyle(.secondary)
            }
            message
            if queued {
                HStack(spacing: 8) {
                    Text("Queued").foregroundStyle(.secondary)
                    if let turn = row.turn, queue.sendingNow.contains(turn) {
                        Text("Sending now…")
                    } else if queue.takeBackAvailable, let turn = row.turn {
                        Button("Send now") { chat.sendNow(turn: turn) }
                            .buttonStyle(.chat("queue", "Send this queued message now"))
                            .help("Interrupt the running turn and send this message now (Control-Return sends a new message this way)")
                        // A queued reload has no text to edit.
                        if !row.reload {
                            Button("Edit") { chat.edit(turn: turn, text: text) }
                                .buttonStyle(.chat("queue", "Edit this queued message"))
                                .help("Take this message out of the queue and edit it in the composer")
                        }
                        Button("Remove") { chat.remove(turn: turn) }
                            .buttonStyle(.chat("queue", "Remove this queued message"))
                            .help("Take this message out of the queue")
                        if queue.queued.count >= 2, queue.queued.first?.turn == turn {
                            Button("Clear queue") { chat.clearQueue() }
                                .buttonStyle(.chat("queue", "Clear the queue"))
                                .help("Take all \(queue.queued.count) queued messages out of the queue")
                        }
                    }
                }
                .font(look.meta)
                .foregroundStyle(Color.accentColor)
            } else if let turn = row.turn, queue.unansweredTurn == turn, queue.takeBackAvailable {
                Button("Edit") { chat.edit(turn: turn, text: text) }
                    .font(look.meta)
                    .foregroundStyle(Color.accentColor)
                    .buttonStyle(.chat("unsend", "Take this message back and edit it"))
                    .help("Take this message back, before the agent answers, and edit it in the composer")
            } else if look.timestamps, let started = row.started {
                Text(started.formatted(date: .omitted, time: .shortened)).font(look.meta).foregroundStyle(.tertiary)
            }
        }
        .padding(right ? .leading : .trailing, 40)
        .frame(maxWidth: .infinity, alignment: right ? .trailing : .leading)
    }

    /// `pieces` as one string: the text as written, each pane as its name on the accent tint, a link
    /// carrying the pane's server and id.
    private func chipText(_ pieces: [MessagePiece]) -> AttributedString {
        var out = AttributedString()
        for piece in pieces {
            switch piece {
            case let .text(text): out += AttributedString(text)
            case let .pane(chip):
                var label = AttributedString("\u{2009}\(chip.name.isEmpty ? chip.pane : chip.name)\u{2009}")
                var url = URLComponents()
                url.scheme = "wheel-pane"
                url.host = "show"
                url.queryItems = [URLQueryItem(name: "server", value: chip.serverId), URLQueryItem(name: "pane", value: chip.pane)]
                label.link = url.url
                label.backgroundColor = Color.accentColor.opacity(0.2)
                label.foregroundColor = .primary
                out += label
            case let .link(url):
                var label = AttributedString("\u{a0}\(LinkPreviews.shared.label(url))\u{2009}")
                label.link = URL(string: url)
                label.backgroundColor = Color.accentColor.opacity(0.2)
                label.foregroundColor = .primary
                out += label
            }
        }
        return out
    }

    /// `pieces` as the bubble draws them: `chipText`, with each link's icon before its name.
    private func chipLine(_ pieces: [MessagePiece]) -> Text {
        pieces.reduce(Text(verbatim: "")) { line, piece in
            guard case let .link(url) = piece else { return Text("\(line)\(Text(chipText([piece])))") }
            let icon = LinkPreviews.shared.icons[url].map { Image(platform: $0.fitted(14)) } ?? Image(systemName: "globe")
            return Text("\(line)\(icon)\(Text(chipText([piece])))")
        }
    }

    /// What a selection of `chipLine` reads: a link's chip takes its icon's place and its label,
    /// and copies as the link.
    private func chipProse(_ pieces: [MessagePiece]) -> RenderedProse {
        var text = ""
        var copies: [RenderedProse.Copy] = []
        for piece in pieces {
            var shown = String(chipText([piece]).characters)
            if case let .link(url) = piece {
                shown = "\u{FFFC}" + shown
                copies.append(.init(range: text.utf16.count ..< text.utf16.count + shown.utf16.count, text: url))
            }
            text += shown
        }
        return RenderedProse(text: text, copies: copies)
    }

    /// A tap on a chip: show its pane, or say it is closed.
    private func openChip(_ url: URL, _ pieces: [MessagePiece]) -> OpenURLAction.Result {
        guard url.scheme == "wheel-pane", let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems,
              let pane = items.first(where: { $0.name == "pane" })?.value else { return .systemAction }
        let server = items.first(where: { $0.name == "server" })?.value ?? ""
        UILog.info("message \(row.id) of \(chat.name): pane chip \(server)/\(pane) tapped")
        if links?.showPane(server, pane) != true {
            closedChip = pieces.compactMap { if case let .pane(c) = $0, c.pane == pane, c.serverId == server { c } else { nil } }.first
        }
        return .handled
    }

    /// The message inside its bubble: attached images first, as in Messages, then the words with
    /// the image paths left out, since the pictures stand for them.
    @ViewBuilder private var message: some View {
        let paths = look.imagesInline ? ChatImages.attachedPaths(in: text) : []
        let words = paths.isEmpty ? text : ChatImages.withoutAttachedImages(text)
        let content = VStack(alignment: look.messageAlign == .right ? .trailing : .leading, spacing: 6) {
            UserImages(chat: chat, id: row.id, paths: paths)
            if !words.isEmpty || paths.isEmpty {
                if let pieces = messagePieces(text: words) {
                    // The pane references the person picked draw as chips, each opening its pane.
                    chipLine(pieces)
                        .font(look.body)
                        .lineSpacing(look.lineSpacing(for: look.size))
                .environment(\.openURL, OpenURLAction { url in openChip(url, pieces) })
                        .selectableText(chipProse(pieces), source: words, id: row.id, chat: chat, style: look.bodyProse)
                        .onAppear { for case let .link(url) in pieces { LinkPreviews.shared.load(url) } }
                        .popover(item: $closedChip) { _ in
                            Text("This pane is closed.").font(look.body).padding(10).presentationCompactAdaptation(.popover)
                        }
                } else {
                    Text(words)
                        .font(look.body)
                        .lineSpacing(look.lineSpacing(for: look.size))
                        .selectableText(.plain(words), source: words, id: row.id, chat: chat, style: look.bodyProse)
                }
            }
        }
        let tight = !paths.isEmpty && words.isEmpty
        switch look.messageStyle {
        case .bubble:
            content
                .padding(.horizontal, tight ? 4 : 12)
                .padding(.vertical, tight ? 4 : 7)
                .background(Color.primary.opacity(queued ? 0.04 : 0.08), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .foregroundStyle(queued ? .secondary : .primary)
        case .wash:
            #if os(iOS)
            // A 35% wash of the accent on a dark page is a dark blue with grey text; on the phone
            // the dark bubble is solid accent with white text.
            let solid = colorScheme == .dark
            #else
            let solid = false
            #endif
            content
                .padding(.horizontal, tight ? 5 : 14)
                .padding(.vertical, tight ? 5 : 8)
                .background(Color.accentColor.opacity(solid ? (queued ? 0.5 : 1) : (queued ? 0.18 : 0.35)), in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                .foregroundStyle(solid ? AnyShapeStyle(.white) : queued ? AnyShapeStyle(.secondary) : AnyShapeStyle(.primary))
        case .accent:
            content
                .padding(.horizontal, tight ? 4 : 12)
                .padding(.vertical, tight ? 4 : 7)
                .background(Color.accentColor.opacity(queued ? 0.5 : 1), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .foregroundStyle(.white)
        case .plain:
            content.foregroundStyle(queued ? .secondary : .primary)
        }
    }
}

/// The images a message of the person's attached, drawn under it like the images of a reply, and
/// opening at full size on a click.
struct UserImages: View {
    @Environment(\.chatAppearance) private var look
    @Environment(\.chatLinks) private var links
    let chat: AgentChat
    let id: Int
    let paths: [String]

    var body: some View {
        if !paths.isEmpty {
            StructuredText(markdown: paths.map { ChatImages.markdownImage(path: $0) }.joined(separator: "\n\n"))
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .textual.imageAttachmentLoader(
                    ChatImageLoader(agent: chat.name, row: id, maxHeight: look.imageMaxHeight, resolver: links))
        #if os(macOS)
                .popover(item: Binding(
                    get: { links?.fullImages[chat.name].flatMap { $0.row == id ? $0 : nil } },
                    set: { if $0 == nil { links?.closeImage(agent: chat.name) } }
                )) { image in
                    ChatImageFull(image: image)
                }
        #endif
        }
    }
}

/// Each reply's links, rich text and selectable prose, kept by agent and row until something
/// they are made from changes. Kept outside the view: the transcript's list rebuilds row views,
/// which would drop anything a row held itself.
@MainActor
enum PreparedReply {
    struct Key: Equatable {
        var text: String
        var look: ChatAppearance
        var settled: Bool
        /// Local times read "today" without a date.
        var day: Date
    }

    struct Value {
        var rich: ChatRich.Prepared
        var prose: RenderedProse
        /// What the links were made from; nil without a resolver.
        var reads: ChatLinkResolver.Reads?
    }

    private static var kept: [String: (key: Key, value: Value)] = [:]
    /// Rows from closed chats are never asked for again; past this many, start over.
    private static let most = 4000

    private static var hits = 0
    private static var misses: [String: Int] = [:]

    static func reply(agent: String, row: Int, links: ChatLinkResolver?, _ key: Key, make: () -> Value) -> Value {
        let slot = "\(agent)\u{0}\(row)"
        let held = kept[slot]
        let current = held.map { held in
            held.key == key && (held.value.reads.map { links?.stillReads($0, look: key.look, agent: agent) ?? false } ?? (links == nil))
        } ?? false
        if let held, current {
            hits += 1
            return held.value
        }
        count(miss: held.map { $0.key == key ? "links" : why(held: $0.key, key) } ?? "new row", links: links)
        if kept.count >= most { kept = [:] }
        let made = make()
        kept[slot] = (key, made)
        return made
    }

    private static func why(held: Key, _ key: Key) -> String {
        if held.text != key.text { return "text" }
        if held.look != key.look { return "look" }
        if held.settled != key.settled { return "settled" }
        return "day"
    }

    /// Every 500 replies prepared again, one log line saying how often the kept one served, why it
    /// did not, and which kinds of link lookup answered anew.
    private static func count(miss reason: String, links: ChatLinkResolver?) {
        misses[reason, default: 0] += 1
        let total = misses.values.reduce(0, +)
        guard total >= 500 else { return }
        let reasons = misses.sorted { $0.value > $1.value }.map { "\($0.key) \($0.value)" }.joined(separator: ", ")
        let moves = (links?.takeMoves() ?? [:]).sorted { $0.value > $1.value }.map { "\($0.key) \($0.value)" }.joined(separator: ", ")
        UILog.info("reply prep: \(hits) kept, \(total) prepared again (\(reasons)); links moved by \(moves.isEmpty ? "nothing" : moves)")
        hits = 0
        misses = [:]
    }
}

/// What each reply's copy button copies, by session and row, so the debug server can press it.
@MainActor
public final class ReplyCopyRegistry {
    public static let shared = ReplyCopyRegistry()
    private var markdown: [String: [Int: String]] = [:]

    func set(_ text: String, agent: String, row: Int) { markdown[agent, default: [:]][row] = text }
    func forget(agent: String, row: Int) { markdown[agent]?[row] = nil }

    /// Press the copy button of reply `row`: its Markdown goes to the pasteboard. False when that
    /// reply is not on screen.
    public func press(agent: String, row: Int) -> Bool {
        guard let text = markdown[agent]?[row] else { return false }
        copyToPasteboard(text)
        return true
    }
}

/// A reply: the agent's Markdown at body size, with headings kept close to it so a `#` does not
/// shout over the conversation. The copy button sits under the last reply of a finished turn,
/// and under any other reply while the pointer is over it.
struct AgentText: View {
    @Environment(\.chatAppearance) private var look
    let chat: AgentChat
    let id: Int
    let text: String
    let copyable: Bool
    @Environment(\.chatLinks) private var links
    /// The composer's ticked lines, which its task boxes show. Held here: typing redraws no reply.
    @State private var ticks = ""
    @State private var hovering = false
    /// The timestamp whose local time the popover shows.
    @State private var timeShown: String?

    /// Whether the reply is done growing: only the last item can still be streaming.
    private var settled: Bool { !chat.isBusy || chat.items.last?.id != id }

    /// The reply's links, rich text and selectable prose. The transcript redraws every row on each
    /// streamed chunk and each keystroke in the composer; these are redone only when something this
    /// reply read changed. Tracking its reads redraws the row when one of its own lookups answers.
    private func prepared(_ pictured: String) -> PreparedReply.Value {
        let agent = chat.name, settled = self.settled
        let key = PreparedReply.Key(text: pictured, look: look, settled: settled, day: Calendar.current.startOfDay(for: .now))
        let value = PreparedReply.reply(agent: agent, row: id, links: links, key) {
            guard let links else {
                return PreparedReply.Value(rich: ChatRich.prepare(pictured), prose: .markdown(ChatRich.prepare(unfoldTags(markdown: pictured)).prose), reads: nil)
            }
            let made = links.linkedReading(pictured, look: look, agent: agent, settled: settled)
            let rich = ChatRich.prepare(made.markdown)
            // A card's words, not its tags, are what a selection counts in and a link sits in.
            let unfolded = unfoldTags(markdown: pictured)
            guard unfolded != pictured else {
                return PreparedReply.Value(rich: rich, prose: .markdown(rich.prose), reads: made.reads)
            }
            let words = links.linkedReading(unfolded, look: look, agent: agent, settled: settled)
            return PreparedReply.Value(rich: rich, prose: .markdown(ChatRich.prepare(words.markdown).prose), reads: words.reads)
        }
        links?.track(value.reads)
        return value
    }

    /// What a click on one of the reply's links does: a timestamp shows its local time, a link the
    /// chat knows runs its action. False for anything else, which is the system's to open.
    private func open(_ url: URL) -> Bool {
        UILog.info("reply \(id) of \(chat.name): link tapped \(url.absoluteString)")
        // A task box or a lettered option fills the composer; nothing is sent.
        if let line = markLine(url: url.absoluteString) {
            chat.draft = toggleMark(draft: chat.draft, line: line)
            UILog.info("composer mark in \(chat.name): \(chat.draft.replacingOccurrences(of: "\n", with: " | "))")
            return true
        }
        if let iso = ChatRich.timestamp(of: url) {
            timeShown = iso
            return true
        }
        guard let links, let action = ChatLinkAction(url: url) else { return false }
        links.click(action, look: look, agent: chat.name, row: id)
        return true
    }

    /// The link action a click on one of this reply's links runs: from the Mac's pointer handler, or
    /// from the phone's `LinkTarget`.
    private func registerOpener() {
        chat.selection.linkOpeners[id] = { url in
            guard !open(url) else { return }
            #if os(macOS)
            NSWorkspace.shared.open(url)
            #else
            UIApplication.shared.open(links?.externalPage(url) ?? url)
            #endif
        }
    }

    var body: some View {
        // The reply with its existing file paths, pane ids and web links as links; the text the
        // selection counts in is the linked one, so a label that shows a file's name selects as such.
        let agent = chat.name, row = id
        let drawn = ChatImages.rewritten(replyMarkdown(markdown: text, draft: ticks), inline: look.imagesInline) {
            ChatImageRegistry.shared.isLoaded($0, agent: agent, row: row)
        }
        let reply = prepared(drawn.markdown)
        let rich = reply.rich
        let shown = rich.markdown
        VStack(alignment: .leading, spacing: 4) {
            // A half-received fence still renders as text, which is what makes this safe to use on
            // a row that grows chunk by chunk.
            StructuredText(shown, syntax: rich.syntax, look: look)
                .font(look.body)
                .foregroundStyle(look.textShade)
                .chatMarkdownStyle(look, agent: chat.name, settled: settled)
                .textual.imageAttachmentLoader(
                    ChatImageLoader(agent: chat.name, row: id, maxHeight: look.imageMaxHeight, resolver: links))
                .textual.emojiAttachmentLoader(ReplyMarkLoader(side: (look.size * 0.85).rounded()))
                .frame(maxWidth: .infinity, alignment: .leading)
                .environment(\.replyRowID, id)
                .onReceive(chat.$draft.map { tickedLines(draft: $0) }.removeDuplicates()) { ticks = $0 }
                .environment(\.openURL, OpenURLAction { url in
                    #if os(macOS)
                    // A pointer click is the transcript's pointer handler's to open, since it tells a
                    // click from a drag that starts on the link; this runs for the keyboard and
                    // accessibility only.
                    if let type = NSApp.currentEvent?.type, type == .leftMouseDown || type == .leftMouseUp { return .handled }
                    #endif
                    return open(url) ? .handled : .systemAction
                })
                .modifier(InlineCodeBoxes(prose: look.inlineCode == .box ? reply.prose : .plain("")))
                .selectableText(reply.prose, source: text, id: id, chat: chat, style: look.bodyProse)
                .drawnText(reply.prose, id: id, chat: chat)
                .chatLinkHover(reply.prose, id: id, chat: chat)
            // Only the end of a finished turn keeps a line for the button; an earlier reply shows it
            // over its own corner while the pointer is on it, so the parts of a turn stay close.
            if copyable { actions }
        }
        .overlay(alignment: .topTrailing) {
            if hovering && !copyable { actions.offset(y: -2) }
        }
        .onHover { hovering = $0 }
        .onAppear {
            ReplyCopyRegistry.shared.set(text, agent: chat.name, row: id)
            registerOpener()
        }
        .onChange(of: text) { ReplyCopyRegistry.shared.set(text, agent: chat.name, row: id) }
        .onChange(of: look) { registerOpener() }
        .onChange(of: links.map(ObjectIdentifier.init)) { registerOpener() }
        .onDisappear {
            ReplyCopyRegistry.shared.forget(agent: chat.name, row: id)
            chat.selection.linkOpeners[id] = nil
        }
        .task(id: drawn.pending) { ChatImageRegistry.shared.waiting(drawn.pending, agent: agent, row: row) }
        .popover(item: Binding(get: { timeShown.map(TimeStamp.init) }, set: { timeShown = $0?.iso })) { stamp in
            Text(ChatRich.localTime(stamp.iso) ?? stamp.iso)
                .font(look.body)
                .padding(10)
                .presentationCompactAdaptation(.popover)
        }
        #if os(macOS)
        .popover(item: Binding(
            get: { links?.fullImages[chat.name].flatMap { $0.row == id ? $0 : nil } },
            set: { if $0 == nil { links?.closeImage(agent: chat.name) } }
        )) { image in
            ChatImageFull(image: image)
        }
        #endif
        #if !os(macOS)
        // No pointer to hover with: a long press on a reply opens the message menu, except over a
        // file or web link, where `LinkTarget` opens the link's.
        .contextMenu { MessageMenuItems(chat: chat, row: id) }
        #endif
    }

    /// The copy button and, when the turn can be forked, the fork button.
    private var actions: some View {
        HStack(spacing: 6) {
            copy
            if chat.forkTurns(row: id) != nil { fork }
        }
    }

    private var fork: some View {
        Button {
            chat.fork(row: id)
        } label: {
            Image(systemName: "arrow.triangle.branch").font(look.meta)
        }
        .buttonStyle(.chat("fork", "Fork the conversation through this turn into a new pane"))
        .foregroundStyle(.secondary)
        .help("Fork the conversation through this turn into a new pane")
    }

    private var copy: some View {
        Button {
            copyToPasteboard(text)
        } label: {
            Image(systemName: "doc.on.doc").font(look.meta)
        }
        .buttonStyle(.chat("copy", "Copy this reply"))
        .foregroundStyle(.secondary)
        .help("Copy this reply")
    }
}

/// A timestamp link's ISO text, as a popover item.
private struct TimeStamp: Identifiable {
    let iso: String
    var id: String { iso }
}

extension ChatAppearance {
    /// `chat.bold.weight`.
    var boldFontWeight: Font.Weight { boldWeight >= 700 ? .bold : .semibold }
    var boldShade: Color { boldColor == .accent ? Racks.Tone.accent.color : Racks.Tone.textStrong.color }
    var textShade: Color { textColor == .strong ? Racks.Tone.textStrong.color : Racks.Tone.textReply.color }
}

extension View {
    /// The block styles a reply's Markdown draws with: paragraphs, headings, inline code and links,
    /// list bullets and spacing, quotes and code blocks as the `chat.*` settings in `look` give them.
    /// `agent` names whose code blocks these are in `CodeBlockRegistry`; `settled` is false while the
    /// reply can still grow.
    func chatMarkdownStyle(_ look: ChatAppearance, agent: String, settled: Bool, bold: Color? = nil) -> some View {
        id(ChatMarkup.Look(look, bold: bold)).textual.paragraphStyle(ChatParagraphStyle(
            lineSpacing: look.lineSpacing(for: look.size) / look.size,
            spacing: look.blockGap(look.paragraphSpacing)))
            .textual.headingStyle(ChatHeadingStyle(look: look))
            .textual.inlineStyle(.chat(look))
            .textual.unorderedListMarker(ChatListMarker(bullet: look.listBullet))
            .textual.listItemSpacing(.fontScaled(top: look.blockGap(look.listSpacing) / look.size))
            .textual.blockQuoteStyle(ChatBlockQuoteStyle(style: look.quoteStyle))
            .textual.tableStyle(ChatTableStyle())
            .textual.tableCellStyle(ChatTableCellStyle(look: look))
            .textual.codeBlockStyle(ChatCodeBlockStyle(look: look, agent: agent, settled: settled))
            .textual.highlighterTheme(look.codeTheme.highlighter)
            .textual.overflowMode(look.codeWrap == .wrap ? .wrap : .scroll)
    }
}

/// A table as wide as the reply with a rule under every row but the last, and none between columns.
struct ChatTableStyle: StructuredText.TableStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .frame(maxWidth: .infinity, alignment: .leading)
            .textual.tableCellSpacing(horizontal: 0, vertical: 1)
            .textual.tableOverlay { layout in
                Canvas { context, size in
                    for rule in layout.horizontalDividers() {
                        context.fill(Path(CGRect(x: 0, y: rule.minY, width: size.width, height: rule.height)), with: .color(.primary.opacity(0.13)))
                    }
                }
            }
            .textual.blockSpacing(.fontScaled(top: 0.6, bottom: 0.9))
    }
}

/// A cell flush with the reply's edge, its header bold and strong. Its own body, since the default's weight sits inside any wrapper's.
struct ChatTableCellStyle: StructuredText.TableCellStyle {
    let look: ChatAppearance

    @ViewBuilder func makeBody(configuration: Configuration) -> some View {
        let cell = configuration.label
            .fontWeight(configuration.row == 0 ? look.boldFontWeight : .regular)
            .textual.lineSpacing(.fontScaled(0.3))
            .padding(.vertical, 10)
            .padding(.trailing, 16)
        if configuration.row == 0 {
            cell.foregroundStyle(look.boldShade)
        } else {
            cell
        }
    }
}

/// Headings at the size and spacing both apps share (`heading_metrics`).
struct ChatHeadingStyle: StructuredText.HeadingStyle {
    let look: ChatAppearance

    func makeBody(configuration: Configuration) -> some View {
        let heading = headingMetrics(level: UInt8(clamping: configuration.headingLevel))
        configuration.label
            .textual.fontScale(heading.scale)
            .textual.blockSpacing(StructuredText.BlockSpacing(top: heading.above, bottom: heading.below))
            .fontWeight(look.boldFontWeight)
            .foregroundStyle(look.boldShade)
    }
}

/// A paragraph with the line height and the space above it that the `chat.*` settings give.
struct ChatParagraphStyle: StructuredText.ParagraphStyle {
    /// Extra space between lines, as a fraction of the font size.
    let lineSpacing: CGFloat
    /// Points above the paragraph, line spacing included (`ChatAppearance.blockGap`).
    let spacing: Double

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .textual.lineSpacing(.fontScaled(lineSpacing))
            .textual.blockSpacing(StructuredText.BlockSpacing(top: spacing))
    }
}

extension InlineStyle {
    /// Inline code smaller than the text around it, so a path in a sentence reads as code without
    /// outweighing the words. `tint` puts a flat fill behind it here; `box` draws a rounded box
    /// behind it from the drawn layout (`InlineCodeBoxes`).
    static func chat(_ look: ChatAppearance) -> InlineStyle {
        let font = FontProperty.font(look.codeFont(look.size)), scale = FontScaleProperty.fontScale(ChatAppearance.inlineCodeScale)
        let style = look.inlineCode == .tint
            ? InlineStyle().code(font, scale, .backgroundColor(Color.primary.opacity(0.07)))
            : InlineStyle().code(font, scale)
        return style.strong(.fontWeight(look.boldFontWeight)).link(AsColoured())
    }
}

/// A list's bullet, with the item's text two ems in: `inset` sets the bullet just inside the
/// text's edge, as Codex draws a list; `hanging` puts it right against the item's text.
struct ChatListMarker: StructuredText.UnorderedListMarker {
    let bullet: ChatAppearance.ListBullet

    func makeBody(configuration _: Configuration) -> some View {
        switch bullet {
        case .inset:
            Image(systemName: "circle.fill")
                .textual.fontScale(0.4)
                .textual.padding(.leading, .fontScaled(0.55))
                .textual.frame(width: .fontScaled(1.5), alignment: .leading)
        case .hanging:
            Image(systemName: "circle.fill")
                .textual.fontScale(0.33)
                .textual.frame(width: .fontScaled(1.5), alignment: .trailing)
        }
    }
}

/// A rounded box behind each stretch of code inside a sentence, found in the layout SwiftUI drew
/// the reply in, so it follows the code across a line break.
private struct InlineCodeBoxes: ViewModifier {
    let prose: RenderedProse

    func body(content: Content) -> some View {
        let code = prose.runs.filter { $0.face == .code }.map(\.range)
        if code.isEmpty {
            content
        } else {
            content.backgroundPreferenceValue(Text.LayoutKey.self) { value in
                GeometryReader { geometry in
                    let drawn = DrawnText(layouts: value.map { DrawnLayout(layout: $0.layout, origin: geometry[$0.origin]) }, blocks: [], prose: prose)
                    Path { path in
                        for range in code {
                            for rect in drawn.rects(for: range) {
                                path.addRoundedRect(in: rect.insetBy(dx: -4, dy: 0), cornerSize: CGSize(width: 6, height: 6), style: .continuous)
                            }
                        }
                    }
                    .fill(Color.primary.opacity(0.08))
                }
                .allowsHitTesting(false)
            }
        }
    }
}

#if !os(macOS)
/// A message's long-press menu: the Mac's right-click items.
struct MessageMenuItems: View {
    let chat: AgentChat
    let row: Int

    var body: some View {
        ForEach(MessageAction.allCases, id: \.self) { action in
            if action.separatedAbove { Divider() }
            Button(action.title, systemImage: action.symbol) { chat.perform(action, onMessage: row) }
        }
    }
}
#endif

/// Puts `text` on the system pasteboard.
func copyImageToPasteboard(_ image: PlatformImage) {
    #if canImport(AppKit)
    NSPasteboard.general.clearContents()
    NSPasteboard.general.writeObjects([image])
    #else
    UIPasteboard.general.image = image
    #endif
}

func copyToPasteboard(_ text: String) {
    #if canImport(AppKit)
    NSPasteboard.general.clearContents()
    NSPasteboard.general.setString(text, forType: .string)
    #else
    UIPasteboard.general.string = text
    #endif
}
