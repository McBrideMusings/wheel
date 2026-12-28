import XCTest

/// Swipes from an agent page to the browser beside it, then opens a backgrounded browser, against the wheeld that
/// `.claude/skills/project-verify/tools/ios-browser-beside.sh` set up. The script reads each page's height, and where
/// each header was drawn on the way.
@MainActor
final class BrowserBesideUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() {
        continueAfterFailure = false
    }

    func testBrowserBesideAnotherPage() throws {
        let app = XCUIApplication.paired(try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON"))
        app.launchEnvironment["WHEEL_NOTIFICATIONS"] = "off"
        app.launch()
        app.openSpace()
        XCTAssertTrue(app.pageTitle.waitForExistence(timeout: 20), "the agent's header shows")
        sync("agent")

        // Beside a browser the agent's page pads itself: its composer clears the home indicator, and the keyboard by the
        // composer's own gap and no more.
        let voice = app.buttons["voice mode"], keyboard = app.keyboards.firstMatch
        XCTAssertTrue(voice.waitForExistence(timeout: 10), "the agent's composer shows")
        let rest = voice.frame.maxY
        XCTAssertGreaterThanOrEqual(app.frame.maxY - rest, 34, "the composer is above the home indicator")
        app.textViews.firstMatch.tap()
        XCTAssertTrue(keyboard.waitForExistence(timeout: 10), "the keyboard rises")
        Thread.sleep(forTimeInterval: 2)
        let gap = keyboard.frame.minY - voice.frame.maxY
        XCTAssertTrue((16...60).contains(gap), "the composer sits on the keyboard, \(gap) pt over it")
        app.staticTexts["Give this agent a task."].tap()
        XCTAssertTrue(keyboard.waitForNonExistence(timeout: 10), "a tap on the conversation closes the keyboard")
        Thread.sleep(forTimeInterval: 1)
        XCTAssertEqual(voice.frame.maxY, rest, accuracy: 1, "the composer is back where it was")

        // Slowly from the agent to the browser, held on the way, so both pages are on screen.
        drag(app, from: 0.85, to: 0.1)
        sync("browser")

        // On to the list, by the header: a browser page keeps sideways drags.

        let title = app.pageTitle.frame
        let origin = app.coordinate(withNormalizedOffset: .zero)
        origin.withOffset(CGVector(dx: title.maxX - 12, dy: title.midY))
            .press(forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: title.maxX - 172, dy: title.midY)),
                   withVelocity: .fast, thenHoldForDuration: 0)
        let row = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'tray row '")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 10), "the backgrounded panes' list shows")
        row.tap()
        sync("tray")
        app.pageBack.tap()
        XCTAssertTrue(row.waitForExistence(timeout: 10), "back returns to the list")
    }

    /// A slow sideways drag held before it lets go.
    private func drag(_ app: XCUIApplication, from: CGFloat, to: CGFloat) {
        app.coordinate(withNormalizedOffset: CGVector(dx: from, dy: 0.4))
            .press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: to, dy: 0.4)),
                   withVelocity: 200, thenHoldForDuration: 1)
        Thread.sleep(forTimeInterval: 2)
    }

    private func sync(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
        let ack = "\(dir)/ack-\(step)"
        let deadline = Date().addingTimeInterval(60)
        while !FileManager.default.fileExists(atPath: ack) && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ack), "the script acknowledged \(step)")
    }
}
