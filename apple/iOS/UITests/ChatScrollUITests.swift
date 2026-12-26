import XCTest

/// Opens a long conversation, flicks it, leaves and returns to its space, and streams replies into it, against a
/// wheeld that `ios-chat-scroll.sh` set up with spaces `proj` (the conversation) and `other`.
@MainActor
final class ChatScrollUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    func testLongTranscript() throws {
        continueAfterFailure = false
        app = .paired(try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON"))
        app.launch()
        allowNotifications()
        app.openSpace("proj")
        sleep(8)
        for _ in 0..<5 { reopen(after: nil) }

        // At the end: a streamed reply stays in view.
        sync("stream-bottom")
        shot("followed")

        sync("record")
        let top = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3))
        let bottom = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.65))
        for (from, to) in Array(repeating: (top, bottom), count: 8) + Array(repeating: (bottom, top), count: 3) {
            from.press(forDuration: 0.02, thenDragTo: to, withVelocity: .fast, thenHoldForDuration: 0)
        }
        sleep(3)
        sync("recorded")

        shot("leaving")
        reopen(after: "other")
        shot("returned")

        // Away from the end: a streamed reply leaves the view where it is.
        shot("away-before")
        sync("stream-away")
        shot("away-after")
    }

    private func reopen(after other: String?) {
        app.pageBack.tap()
        if let other {
            app.openSpace(other)
            sleep(2)
            app.pageBack.tap()
        }
        sleep(1)
        app.openSpace("proj")
        sleep(4)
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/scroll-\(name).png"))
    }

    private func allowNotifications() {
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }
    }

    private func sync(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
        for _ in 0..<1200 where !FileManager.default.fileExists(atPath: "\(dir)/ack-\(step)") { Thread.sleep(forTimeInterval: 0.25) }
    }
}
