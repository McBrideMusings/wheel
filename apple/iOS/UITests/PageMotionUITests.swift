import XCTest

/// Walks every page change with real taps, so `.claude/skills/project-verify/tools/ios-page-motion.sh`
/// can record the transitions: home and a space, the panes list, the backgrounded list and a pane open
/// from it, and the session overview. The script starts recording at `step-ready`.
@MainActor
final class PageMotionUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    func testPageMotion() throws {
        app = .paired(try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON"))
        app.launch()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }
        XCTAssertTrue(app.buttons["space wheel"].waitForExistence(timeout: 40), "home lists the space")
        record("ready")

        app.openSpace("wheel")
        XCTAssertTrue(app.panesOpener.waitForExistence(timeout: 10), "the space opens")
        pause()
        app.panesOpener.tap()
        let list = app.descendants(matching: .any)["panes list"]
        XCTAssertTrue(list.waitForExistence(timeout: 5), "the panes list opens")
        pause()
        app.pageBack.tap()
        XCTAssertTrue(list.waitForNonExistence(timeout: 5), "back closes the panes list")
        pause()

        app.spaceMenu.tap()
        app.buttons["Overview"].tap()
        XCTAssertTrue(app.buttons["overview close"].waitForExistence(timeout: 5), "the overview opens")
        pause()
        app.buttons["overview close"].tap()
        XCTAssertTrue(app.buttons["overview close"].waitForNonExistence(timeout: 5), "the overview closes")
        pause()

        // The backgrounded panes are the last page.
        let tray = app.descendants(matching: .any)["tray list"]
        app.swipeLeft()
        XCTAssertTrue(tray.waitForExistence(timeout: 5), "the second page is the backgrounded list")
        pause()
        app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'tray row '")).firstMatch.tap()
        XCTAssertTrue(tray.waitForNonExistence(timeout: 5), "a row opens its pane")
        pause()
        app.pageBack.tap()
        XCTAssertTrue(tray.waitForExistence(timeout: 5), "back returns to the list")
        pause()
        app.pageBack.tap()
        XCTAssertTrue(app.buttons["space wheel"].waitForExistence(timeout: 5), "back returns home")
        pause()
        record("done")
    }

    private func pause() {
        Thread.sleep(forTimeInterval: 1.2)
    }

    /// Writes `<sync>/step-<name>` and waits for the script's `<sync>/ack-<name>`.
    private func record(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
        let ack = "\(dir)/ack-\(step)"
        let deadline = Date().addingTimeInterval(90)
        while !FileManager.default.fileExists(atPath: ack) && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ack), "the script acknowledged \(step)")
    }
}
