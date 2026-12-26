import SwiftUI
import UIKit
import XCTest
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
}
