import Foundation
import Testing
import WheelKit
@testable import WheelUI

@MainActor @Suite struct LiveLineTests {
    private func isLive(_ item: ChatItem) -> Bool {
        if case .live = item { true } else { false }
    }

    @Test func theLiveLineFollowsTheRunningTurnAndGoesWhenItEnds() {
        let chat = AgentChat(name: "claude")
        chat.apply(StampedEvent(.user(turn: 1, text: "first")))
        chat.apply(StampedEvent(.turnStart(turn: 1)))
        chat.apply(StampedEvent(.text("answer")))
        chat.apply(StampedEvent(.turnEnd(turn: 1, stopReason: "end_turn")))
        #expect(chat.displayItems.map(\.id) == chat.items.map(\.id))
        chat.state = .busy(queued: 0)
        chat.apply(StampedEvent(.user(turn: 2, text: "second")))
        chat.apply(StampedEvent(.turnStart(turn: 2)))
        #expect(chat.displayItems.count == chat.items.count + 1)
        #expect(chat.displayItems.last.map(isLive) == true)
        // A message sent while the turn runs waits below the live line.
        chat.apply(StampedEvent(.user(turn: 3, text: "third")))
        #expect(chat.displayItems.count == chat.items.count + 1)
        #expect(chat.displayItems.last.map(isLive) == false)
        #expect(chat.displayItems.dropLast().last.map(isLive) == true)
        chat.state = .ready
        #expect(!chat.displayItems.contains(where: isLive))
        #expect(chat.displayItems.map(\.id) == chat.items.map(\.id))
    }
}
