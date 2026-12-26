import XCTest

/// The page's one ⋯ and its close warning, with real taps, against a wheeld that
/// `.claude/skills/project-verify/tools/ios-close.sh` set up: one space holding the fake agent, an idle terminal
/// and a terminal running `sleep`. At each step the test writes `<sync>/step-<name>` and waits for `<sync>/ack-<name>`.
final class CloseUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() { continueAfterFailure = false }

    func testClose() throws {
        app = .paired(try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON"))
        app.launch()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }
        app.openSpace()

        XCTAssertTrue(app.buttons["view switch"].waitForExistence(timeout: 30), "a Claude chat carries the switch")
        XCTAssertEqual(app.buttons["view switch"].label, "Show in Terminal")
        shot("agent")

        sync("idle")
        XCTAssertFalse(app.buttons["view switch"].isHittable, "a plain terminal has no switch")
        openMenu()
        XCTAssertTrue(app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Folder'")).firstMatch.exists, "the menu holds Folder")
        for title in ["Pane info", "Change kind", "Close Pane", "New Pane", "Rename Space", "Close Space"] {
            XCTAssertTrue(app.buttons[title].exists, "the menu holds \(title)")
        }
        for title in ["Pin", "Settings", "Overview", "Show as Chat", "Show in Terminal"] {
            // A neighbouring page keeps its buttons in the tree; only one that can be tapped is in the menu.
            XCTAssertFalse(app.buttons.matching(identifier: title).allElementsBoundByIndex.contains { $0.isHittable }, "the menu has no \(title)")
        }
        shot("menu")
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Folder'")).firstMatch.tap()
        let search = app.textFields["folder search"]
        XCTAssertTrue(search.waitForExistence(timeout: 10), "Folder opens the folder sheet")
        shot("folder")
        search.tap()
        search.typeText("/")
        shot("folder-path")
        app.buttons["folder close"].tap()
        openMenu()
        app.buttons["Close Pane"].tap()
        XCTAssertFalse(app.alerts.firstMatch.waitForExistence(timeout: 3), "an idle shell closes without asking")
        sync("closed")

        openMenu()
        app.buttons["Close Pane"].tap()
        let pane = app.alerts["Close this pane?"]
        XCTAssertTrue(pane.waitForExistence(timeout: 10), "a running program is asked about")
        XCTAssertTrue(pane.staticTexts["sleep is still running"].exists, "and named")
        shot("close-pane")
        pane.buttons["Cancel"].tap()
        sync("cancelled")

        openMenu()
        app.buttons["Close Space"].tap()
        let space = app.alerts.firstMatch
        XCTAssertTrue(space.waitForExistence(timeout: 10), "closing the space is asked about too")
        shot("close-space")
        space.buttons["Close Space"].tap()
        XCTAssertFalse(space.waitForExistence(timeout: 3))
        sync("space-closed")
    }

    private func openMenu() {
        XCTAssertTrue(app.paneMenu.waitForExistence(timeout: 20))
        app.paneMenu.tap()
        XCTAssertTrue(app.buttons["Pane info"].waitForExistence(timeout: 10), "the menu opens")
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        Thread.sleep(forTimeInterval: 1)
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/close-\(name).png"))
    }

    private func sync(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
        let ack = "\(dir)/ack-\(step)"
        let deadline = Date().addingTimeInterval(90)
        while !FileManager.default.fileExists(atPath: ack) && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ack), "the script acknowledged \(step)")
        Thread.sleep(forTimeInterval: 1)
    }
}
