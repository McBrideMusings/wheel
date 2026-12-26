import XCTest

/// Flicks a long transcript up and down while `ios-chat-scroll.sh` records the screen.
@MainActor
final class ChatScrollUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    func testFlickTranscript() throws {
        continueAfterFailure = false
        let app = XCUIApplication.paired(try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON"))
        app.launch()
        allowNotifications()
        app.openSpace()
        XCTAssertTrue(app.pageTitle.waitForExistence(timeout: 40), "the chat shows once paired")
        sleep(3)
        sync("ready")
        let top = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3))
        let bottom = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.65))
        for (from, to) in Array(repeating: (top, bottom), count: 8) + Array(repeating: (bottom, top), count: 8) {
            from.press(forDuration: 0.02, thenDragTo: to, withVelocity: .fast, thenHoldForDuration: 0)
        }
        sleep(2)
        sync("done")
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
