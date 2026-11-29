import SwiftUI
import WheelKit

/// How a chat draws a card the agent put in its transcript (`wheel agent card`). What a card shows is live state the
/// app holds (the pane's status, its agent's latest reply, a waiting request, the artifact's page), so the app supplies
/// the view through the environment; with none, a card draws as its name in a frame.
public struct ChatCards: Sendable {
    public var draw: @MainActor @Sendable (_ card: CardRef, _ chat: AgentChat) -> AnyView

    public init(draw: @escaping @MainActor @Sendable (CardRef, AgentChat) -> AnyView) {
        self.draw = draw
    }

    public static let none = ChatCards { card, _ in AnyView(CardFrame { Text(card.title).font(ChatFont.line) }) }
}

private struct ChatCardsKey: EnvironmentKey {
    static let defaultValue = ChatCards.none
}

extension EnvironmentValues {
    public var chatCards: ChatCards {
        get { self[ChatCardsKey.self] }
        set { self[ChatCardsKey.self] = newValue }
    }
}

/// A card's frame in the transcript: a grouped box the width of the column.
public struct CardFrame<Content: View>: View {
    let content: Content

    public init(@ViewBuilder content: () -> Content) {
        self.content = content()
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 6) { content }
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
    }
}

struct CardRow: View {
    @Environment(\.chatCards) private var cards
    let chat: AgentChat
    let card: CardRef

    var body: some View { cards.draw(card, chat) }
}
