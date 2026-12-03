import XCTest

/// The agent chat draws the reply as it streams in, before the turn ends (wheel-622r), against a wheeld that
/// `.claude/skills/project-verify/tools/ios-chat-stream.sh` set up: one space holding the fake agent's pane. At step
/// `ready` the script sends "work gaps", whose reply `The tests pass. Nothing else needs changing.` arrives in three
/// parts 2.5 s apart; shots go to `<shots>/stream-<state>.png`.
@MainActor
final class ChatStreamUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    func testReplyStreams() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        app = .paired(pair)
        app.launch()
        allowNotifications()
        app.openSpace()
        XCTAssertTrue(app.buttons["agent-header"].waitForExistence(timeout: 40), "the chat shows once paired")
        sync("ready")

        let stop = app.buttons["composer stop"]
        XCTAssertTrue(stop.waitForExistence(timeout: 20), "the turn runs: the action button is Stop")
        let first = text("The tests pass.")
        XCTAssertTrue(first.waitForExistence(timeout: 30), "the reply's first part shows")
        // The turn is still running and the last part has not arrived: the reply is drawn as it streams.
        XCTAssertTrue(stop.exists, "the first part shows while the turn still runs")
        XCTAssertFalse(text("needs changing.").exists, "the first part shows before the last part arrives")
        shot("partial")

        XCTAssertTrue(text("Nothing else needs changing.").waitForExistence(timeout: 20), "the whole reply shows")
        XCTAssertTrue(waitUntil { !stop.exists }, "the turn ends")
        shot("whole")
        sync("done")
    }

    private func text(_ part: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", part)).firstMatch
    }

    private func waitUntil(_ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(15)
        while Date() < deadline {
            if condition() { return true }
            Thread.sleep(forTimeInterval: 0.25)
        }
        return condition()
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        let png = XCUIScreen.main.screenshot().pngRepresentation
        try? png.write(to: URL(fileURLWithPath: "\(dir)/stream-\(name).png"))
    }

    private func sync(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
        let ack = "\(dir)/ack-\(step)"
        let deadline = Date().addingTimeInterval(90)
        while !FileManager.default.fileExists(atPath: ack) && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ack), "the script acknowledged \(step)")
    }

    private func allowNotifications() {
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }
    }
}
