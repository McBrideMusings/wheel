import SwiftUI
import UIKit
import XCTest
import WheelKit
@testable import WheelUI

/// The chat's list holds the text being read where it is when a row's height changes.
@MainActor
final class TranscriptListTests: XCTestCase {
    private final class Height: ObservableObject {
        @Published var value: CGFloat = 100
    }

    private final class Spot {
        var y: CGFloat = 0
    }

    private struct Picture: View {
        @ObservedObject var height: Height

        var body: some View { Color.red.frame(height: height.value) }
    }

    /// A reply with a picture above its text; `spot` reads where the text ends on screen.
    private struct Reply: View {
        let picture: Height
        let chat: AgentChat
        let spot: Spot

        var body: some View {
            let words = (0..<80).map { "line \($0)" }.joined(separator: "\n")
            VStack(alignment: .leading, spacing: 0) {
                Picture(height: picture)
                Text(words)
                Color.clear.frame(height: 1)
                    .onGeometryChange(for: CGFloat.self, of: { $0.frame(in: .global).minY }) { spot.y = $0 }
            }
            .drawnText(.plain(words), id: 5, chat: chat)
        }
    }

    private func spin() { RunLoop.current.run(until: Date().addingTimeInterval(0.6)) }

    func testAHeightChangeAboveTheTextBeingReadDoesNotMoveIt() throws {
        let chat = AgentChat(name: "w1")
        let spot = Spot()
        let above = Height(), inside = Height()
        let scroller = TranscriptScroller(chat: chat)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.first as? UIWindowScene)
        let window = UIWindow(windowScene: scene)
        window.frame = CGRect(x: 0, y: 0, width: 390, height: 700)
        window.rootViewController = UIViewController()
        scroller.view.frame = window.bounds
        window.rootViewController?.view.addSubview(scroller.view)
        window.isHidden = false
        defer { window.isHidden = true }
        scroller.update(TranscriptList(
            chat: chat, entries: (0..<12).map { .item($0) }, endRequest: chat.endRequest, revealCall: nil
        ) { entry in
            switch entry {
            case .item(3): AnyView(Picture(height: above))
            case .item(5): AnyView(Reply(picture: inside, chat: chat, spot: spot))
            default: AnyView(Color.blue.frame(height: 200))
            }
        }, environment: EnvironmentValues())
        spin()

        // Scrolled back into the reply, its picture above the view.
        chat.pinned = false
        scroller.view.scrollToItem(at: IndexPath(item: 5, section: 0), at: .top, animated: false)
        spin()
        scroller.view.contentOffset.y += 500
        spin()
        let read = spot.y

        for height: CGFloat in [500, 40] {
            inside.value = height
            spin()
            XCTAssertEqual(spot.y, read, accuracy: 1, "a picture above in the same reply, \(height) tall")
        }
        for height: CGFloat in [600, 50] {
            above.value = height
            spin()
            XCTAssertEqual(spot.y, read, accuracy: 1, "a row above, \(height) tall")
        }
    }

    private final class Heights {
        var of: [TranscriptEntry: CGFloat] = [:]
    }

    /// Turns of work and reply: one line, several, or a table.
    private func conversation(turns: Int) -> AgentChat {
        let chat = AgentChat(name: "w2")
        let line = "The guard blocked both commands, so nothing changed and I will read what it matches on."
        let table = "| Part | Count | Price |\n|---|---|---|\n" + (1...6).map { "| Lucia, hairstyles \($0) | 4 | 75 |" }.joined(separator: "\n")
        for turn in 1...UInt64(turns) {
            let reply = switch turn % 4 {
            case 0: table
            case 1: line
            case 2: "\(line)\n\n\(line) \(line)"
            default: "Installed:\n\n- `gta-prod.sh launcher install`\n- the docs\n\n\(table)"
            }
            for event: AgentEvent in [
                .turnStart(turn: turn),
                .toolCall(id: "c\(turn)", title: "ls", kind: "execute", status: "completed", content: []),
                .text(reply),
                .turnEnd(turn: turn, stopReason: "end_turn"),
            ] { chat.apply(StampedEvent(event, at: Date())) }
        }
        return chat
    }

    private func list(_ chat: AgentChat, _ heights: Heights) -> TranscriptList {
        let items = chat.displayItems
        return TranscriptList(chat: chat, entries: items.map { .item($0.id) }, endRequest: chat.endRequest, revealCall: nil) { entry in
            guard case let .item(id) = entry, let item = items.first(where: { $0.id == id }) else { return AnyView(EmptyView()) }
            return AnyView(ChatItemView(chat: chat, item: item, copyable: false, context: RowContext())
                .frame(maxWidth: .infinity)
                .padding(EdgeInsets(top: 12, leading: 14, bottom: 0, trailing: 14))
                .onGeometryChange(for: CGFloat.self, of: \.size.height) { heights.of[entry] = $0 })
        }
    }

    private func wait() { RunLoop.current.run(until: Date().addingTimeInterval(0.15)) }

    private func assertWhole(_ scroller: TranscriptScroller, _ heights: Heights, _ when: String) {
        let view = scroller.view
        for path in view.indexPathsForVisibleItems.sorted() {
            guard let cell = view.cellForItem(at: path), case let .item(id)? = scroller.entry(at: path),
                  let height = heights.of[.item(id)] else { continue }
            XCTAssertEqual(cell.bounds.height, height, accuracy: 1, "\(when): row \(path.item), item \(id)")
        }
    }

    func testEveryRowIsAsTallAsItsContent() throws {
        let chat = conversation(turns: 30)
        let heights = Heights()
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.first as? UIWindowScene)
        let window = UIWindow(windowScene: scene)
        window.frame = CGRect(x: 0, y: 0, width: 390, height: 700)
        window.rootViewController = UIViewController()
        window.isHidden = false
        defer { window.isHidden = true }

        for opening in 1...3 {
            let scroller = TranscriptScroller(chat: chat)
            scroller.view.frame = window.bounds
            window.rootViewController?.view.addSubview(scroller.view)
            scroller.update(list(chat, heights), environment: EnvironmentValues())
            wait()
            assertWhole(scroller, heights, "opening \(opening)")
            chat.pinned = false
            var step = 0
            while scroller.view.contentOffset.y > 0, step < 60 {
                scroller.view.contentOffset.y = max(0, scroller.view.contentOffset.y - 300)
                wait()
                step += 1
                assertWhole(scroller, heights, "opening \(opening), up \(step)")
            }
            for down in 1...12 {
                scroller.view.contentOffset.y += 450
                wait()
                assertWhole(scroller, heights, "opening \(opening), down \(down)")
            }
            scroller.leave()
            scroller.view.removeFromSuperview()
        }
    }
}
