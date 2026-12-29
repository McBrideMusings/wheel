import SwiftUI
import WheelKit

/// One agent's conversation: the person's messages, and each turn's parts — reply text,
/// reasoning, tool calls — in the order they arrived.
public struct TranscriptView: View {
    @ObservedObject var chat: AgentChat
    /// What an empty conversation says.
    let empty: String
    /// The permission requests waiting on a person, which the rows mark.
    let permissions: PermissionQueue
    /// How the chat draws, from the `chat.*` settings resolved for the chat's space.
    let look: ChatAppearance
    /// What an empty conversation can do about past ones; nil leaves it showing only `empty`.
    let conversations: ConversationActions?
    /// The conversations the pane showed before this one, drawn dimmed above it.
    @ObservedObject var earlier: EarlierConversations
    @Environment(\.transcriptPlatform) private var platform
    @Environment(\.spaceShown) private var spaceShown
    @Environment(\.chatLinks) private var links

    public init(chat: AgentChat, empty: String, permissions: PermissionQueue = PermissionQueue(), look: ChatAppearance = .standard, conversations: ConversationActions? = nil, earlier: EarlierConversations = .none) {
        self.chat = chat
        self.empty = empty
        self.permissions = permissions
        self.look = look
        self.conversations = conversations
        self.earlier = earlier
    }

    public var body: some View {
        content
            .environment(\.chatAppearance, look)
            .onChange(of: look.layout, initial: true) { chat.layout = look.layout }
            #if os(iOS)
            .fullScreenCover(item: Binding(
                get: { links?.fullImages[chat.name] },
                set: { if $0 == nil { links?.closeImage(agent: chat.name) } }
            )) { image in
                ChatLightbox(image: image, agent: chat.name, close: { links?.closeImage(agent: chat.name) }, links: links)
            }
            #endif
    }

    @ViewBuilder private var content: some View {
        if chat.rows.isEmpty && earlier.list.isEmpty {
            // Outside the scroll view, so it sits in the middle of the space the transcript has
            // rather than pinned to the bottom of an empty scroll.
            VStack(spacing: 12) {
                Text(empty)
                    .font(look.body)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                if let conversations { RecentConversations(chat: chat, actions: conversations) }
            }
                .padding(24)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if spaceShown {
            transcript
        } else {
            // A hidden space stays mounted, and a table in it is laid out and drawn on every grid
            // resize. The list is taken out of the tree instead; showing the space builds it again
            // at the end, or where it was left.
            Color.clear
        }
    }

    @ViewBuilder private var transcript: some View {
        #if os(iOS)
        list
        #endif
    }

    #if os(iOS)
    private var list: some View {
        let finished = chat.items
        let items = chat.displayItems
        let replyEnds = lastRepliesOfFinishedTurns(finished, busy: chat.isBusy)
        let context = RowContext(
            waiting: permissions.waiting,
            places: permissions.places,
            waitingCount: permissions.count,
            busy: chat.isBusy,
            expanded: chat.expanded,
            openDiffs: chat.openDiffs
        )
        var entries: [TranscriptEntry] = []
        for past in earlier.list {
            entries.append(.divider(past.id))
            for item in past.chat?.items ?? [] { entries.append(.earlier(past.id, item.id)) }
        }
        if items.isEmpty { entries.append(.empty) }
        entries += items.map { .item($0.id) }
        let at = Dictionary(items.enumerated().map { ($1.id, $0) }, uniquingKeysWith: { first, _ in first })
        return TranscriptList(chat: chat, entries: entries, endRequest: chat.endRequest, revealCall: chat.revealCall) { entry in
            switch entry {
            case let .divider(id):
                guard let past = earlier.list.first(where: { $0.id == id }) else { return AnyView(EmptyView()) }
                return AnyView(EarlierDivider(item: past, block: conversationBlock(chat)) { earlier.resume(past.id) }
                    .frame(maxWidth: look.maxWidth ?? .infinity)
                    .frame(maxWidth: .infinity)
                    .padding(EdgeInsets(top: 12, leading: 14, bottom: 4, trailing: 14))
                    .onAppear { earlier.request(past.id) })
            case let .earlier(id, itemID):
                guard let old = earlier.list.first(where: { $0.id == id })?.chat,
                      let index = old.items.firstIndex(where: { $0.id == itemID }) else { return AnyView(EmptyView()) }
                return AnyView(ChatItemView(chat: old, item: old.items[index], copyable: false, context: RowContext())
                    .opacity(0.5)
                    .frame(maxWidth: look.maxWidth ?? .infinity)
                    .frame(maxWidth: .infinity)
                    .padding(EdgeInsets(top: gap(before: index, in: old.items), leading: 14, bottom: 0, trailing: 14)))
            case .empty:
                return AnyView(Text(empty)
                    .font(look.body)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity)
                    .padding(EdgeInsets(top: 24, leading: 14, bottom: 12, trailing: 14)))
            case let .item(id):
                guard let index = at[id] else { return AnyView(EmptyView()) }
                let item = items[index]
                return AnyView(ChatItemView(chat: chat, item: item, copyable: replyEnds.contains(item.id), context: context)
                    .frame(maxWidth: look.maxWidth ?? .infinity)
                    .frame(maxWidth: .infinity)
                    .padding(EdgeInsets(
                        top: gap(before: index, in: items) + (index == 0 ? 12 : 0),
                        leading: 14,
                        bottom: index == items.count - 1 ? 12 : 0,
                        trailing: 14)))
            }
        }
        // Rows scroll under whatever the pane floats over the top.
        .ignoresSafeArea(.container, edges: .top)
        // Away from the newest message, a round down-arrow centred over the transcript's foot goes back to it.
        .overlay(alignment: .bottom) {
            if chat.awayFromEnd {
                Button {
                    UILog.info("transcript \(chat.name): scroll to bottom tapped")
                    chat.endRequest += 1
                } label: {
                    Image(systemName: "arrow.down")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(.primary)
                        .frame(width: 36, height: 36)
                        .background(.regularMaterial, in: Circle())
                        .overlay(Circle().strokeBorder(Color.secondary.opacity(0.25)))
                        .shadow(color: .black.opacity(0.15), radius: 4, y: 1)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .padding(.bottom, 10)
                .accessibilityLabel("Scroll to the newest message")
                .accessibilityIdentifier("scroll to bottom")
            }
        }
        // A hardware keyboard's printable key typed over the transcript goes to the composer;
        // the Mac does the same from its key monitor, which sees the table view's keys.
        .focusable(HardwareKeyboard.shared.connected)
        .focusEffectDisabled()
        .onKeyPress(phases: .down) { press in
            guard press.modifiers.isDisjoint(with: [.command, .control, .option]),
                  AgentChat.isTyped(press.characters)
            else { return .ignored }
            chat.typeIntoComposer(press.characters)
            return .handled
        }
        .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { chat.frameInWindow = $0 }
        .onAppear { platform.appear(chat) }
        .onDisappear {
            chat.frameInWindow = .zero
            platform.disappear(chat)
        }
    }
    #endif

    /// The ids of the rows that carry a turn's copy button: the last reply text of each finished
    /// turn, whatever follows it in the turn (a tool call, a tool group). A turn runs from one
    /// message to the next; it is finished when a message that has started follows it, or nothing
    /// follows and the agent is idle. A queued message below means the turn above it is still
    /// running.
    private func lastRepliesOfFinishedTurns(_ items: [ChatItem], busy: Bool) -> Set<Int> {
        var ends = Set<Int>()
        var finished = !busy
        var found = false
        for item in items.reversed() {
            guard case let .row(row) = item else { continue }
            switch row.row.kind {
            case let .user(_, queued):
                if !queued {
                    finished = true
                    found = false
                }
            case .agent:
                if finished && !found {
                    ends.insert(item.id)
                    found = true
                }
            default:
                break
            }
        }
        return ends
    }

    /// Space above an item: `turnGap` between turns, `replyGap` between a message and the reply
    /// under it, `partGap` between the parts of one reply.
    private func gap(before index: Int, in items: [ChatItem]) -> CGFloat {
        chatGap(before: index, in: items, look: look)
    }
}

@MainActor private func chatGap(before index: Int, in items: [ChatItem], look: ChatAppearance) -> CGFloat {
    guard index > 0 else { return 0 }
    if items[index].isUser { return look.turnGap }
    return items[index - 1].isUser ? look.replyGap : look.partGap
}

/// The end of a conversation as a picture of it: its last rows, bottom first. Unlike `TranscriptView` it writes nothing
/// to the chat, so the pane that shows the same conversation keeps its scroll position.
public struct TranscriptPreview: View {
    @ObservedObject var chat: AgentChat
    let empty: String
    let look: ChatAppearance
    /// More rows than a pane's height holds.
    private static let rows = 12

    public init(chat: AgentChat, empty: String, look: ChatAppearance = .standard) {
        self.chat = chat
        self.empty = empty
        self.look = look
    }

    public var body: some View {
        let items = Array(chat.displayItems.suffix(Self.rows))
        VStack(spacing: 0) {
            if items.isEmpty {
                Text(empty).font(look.body).foregroundStyle(.secondary)
            }
            ForEach(Array(items.enumerated()), id: \.element.id) { index, item in
                ChatItemView(chat: chat, item: item, copyable: false, context: RowContext())
                    .frame(maxWidth: .infinity)
                    .padding(.top, chatGap(before: index, in: items, look: look))
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 12)
        .fixedSize(horizontal: false, vertical: true)
        // minHeight 0: without it the frame grows to the rows and its parent centres them, cutting the newest off.
        .frame(maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: items.isEmpty ? .center : .bottom)
        .clipped()
        .environment(\.chatAppearance, look)
    }
}

/// The requests waiting on a person, as the transcript marks them on tool lines: this agent's
/// tool calls with a request open, each one's place in the queue across every agent, and how
/// many wait in all.
public struct PermissionQueue: Equatable {
    public var waiting: Set<String>
    public var places: [String: Int]
    public var count: Int

    public init(waiting: Set<String> = [], places: [String: Int] = [:], count: Int = 0) {
        self.waiting = waiting
        self.places = places
        self.count = count
    }

    /// `agent`'s requests among every pending one, in wheeld's order; another agent's never count.
    public init(agent: String, perms: [PermInfo]) {
        let mine = perms.filter { $0.agent == agent }
        self.init(
            waiting: Set(mine.compactMap(\.toolCall)),
            places: Dictionary(mine.enumerated().compactMap { index, perm in perm.toolCall.map { ($0, index + 1) } },
                               uniquingKeysWith: { first, _ in first }),
            count: mine.count
        )
    }
}
