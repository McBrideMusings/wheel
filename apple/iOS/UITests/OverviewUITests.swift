import XCTest

/// Drives the session overview with real taps and swipes, against a wheeld that
/// `.claude/skills/project-verify/tools/ios-overview.sh` set up: space `wheel` holding a fake agent with a long
/// conversation and a terminal, then space `turnstile` holding a terminal. The script passes `WHEEL_PAIR_JSON`,
/// `WHEEL_SYNC_DIR`, `WHEEL_SHOTS` and the pane ids `WHEEL_AGENT_PANE`, `WHEEL_TERM_PANE` and `WHEEL_OTHER_PANE`.
@MainActor
final class OverviewUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    func testOverview() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let agent = try XCTUnwrap(env["WHEEL_AGENT_PANE"], "WHEEL_AGENT_PANE")
        let term = try XCTUnwrap(env["WHEEL_TERM_PANE"], "WHEEL_TERM_PANE")
        let other = try XCTUnwrap(env["WHEEL_OTHER_PANE"], "WHEEL_OTHER_PANE")
        app = .paired(pair)
        app.launch()
        allowNotifications()
        app.openSpace("wheel")

        // Scrolled back through the conversation, so opening the overview has a place to lose.
        let down = app.buttons["scroll to bottom"]
        XCTAssertTrue(app.pageTitle.waitForExistence(timeout: 20), "the chat is shown")
        app.swipeDown(velocity: .fast)
        XCTAssertTrue(down.waitForExistence(timeout: 5), "the chat is scrolled back")

        app.spaceMenu.tap()
        app.buttons["Overview"].firstMatch.tap()
        let overview = app.buttons["overview close"]
        XCTAssertTrue(overview.waitForExistence(timeout: 5), "the header's button opens the overview")
        let agentRect = app.buttons["overview pane \(agent)"], termRect = app.buttons["overview pane \(term)"]
        XCTAssertTrue(agentRect.exists && termRect.exists, "one rect per pane of the space")
        XCTAssertLessThan(agentRect.frame.maxX, termRect.frame.minX, "two columns, in the grid's order")
        XCTAssertTrue(app.descendants(matching: .any)["Space 1 of 2"].exists, "a dot per space of the session")
        shot("first-space")
        sync("previewing")

        app.buttons["overview close"].tap()
        XCTAssertTrue(waitGone(overview), "X closes the overview")
        XCTAssertTrue(down.exists, "the chat keeps its scroll position")

        app.spaceMenu.tap()
        app.buttons["Overview"].firstMatch.tap()
        XCTAssertTrue(overview.waitForExistence(timeout: 5), "it opens again")
        app.swipeLeft(velocity: .fast)
        let otherRect = app.buttons["overview pane \(other)"]
        XCTAssertTrue(app.descendants(matching: .any)["Space 2 of 2"].waitForExistence(timeout: 5), "a swipe moves to the next space")
        XCTAssertTrue(waitUntil { otherRect.isHittable }, "its pane is a rect")
        shot("second-space")
        otherRect.tap()
        XCTAssertTrue(waitGone(overview), "a tap on a rect closes the overview")
        XCTAssertTrue(app.pageTitle.waitForExistence(timeout: 5), "and shows that terminal's page")
        sync("other-space")

        // A page that is not a chat holds Overview in its ⋯.
        app.spaceMenu.tap()
        app.buttons["Overview"].firstMatch.tap()
        XCTAssertTrue(overview.waitForExistence(timeout: 5), "a terminal page opens the overview")

        // ⋯ acts on the pane of the space swiped to, not the space the phone shows.
        app.swipeRight(velocity: .fast)
        XCTAssertTrue(app.descendants(matching: .any)["Space 1 of 2"].waitForExistence(timeout: 5), "a swipe moves back")
        app.buttons["Pane menu"].firstMatch.tap()
        app.buttons["Pin"].tap()
        sync("pinned")

        app.buttons["overview server"].tap()
        app.buttons["second"].tap()
        XCTAssertTrue(waitGone(overview), "picking a server closes the overview")
        sync("done")
    }

    private func waitUntil(_ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(15)
        while Date() < deadline {
            if condition() { return true }
            Thread.sleep(forTimeInterval: 0.25)
        }
        return condition()
    }

    private func waitGone(_ element: XCUIElement) -> Bool { waitUntil { !element.exists } }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        let png = XCUIScreen.main.screenshot().pngRepresentation
        try? png.write(to: URL(fileURLWithPath: "\(dir)/overview-\(name).png"))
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
