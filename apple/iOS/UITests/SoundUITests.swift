import XCTest

/// Starts a quiet tone with a real tap on a browser page and on an artifact page, against the wheeld that
/// `.claude/skills/project-verify/tools/ios-sound.sh` set up (space `tones`: the browser pane `WHEEL_BROWSER`, then the
/// web pane `WHEEL_WEB`), and reads the speaker's words from home's row and the panes list.
@MainActor
final class SoundUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    func testSoundMarks() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let browser = try XCTUnwrap(env["WHEEL_BROWSER"], "WHEEL_BROWSER")
        let web = try XCTUnwrap(env["WHEEL_WEB"], "WHEEL_WEB")
        app = .paired(pair)
        app.launchEnvironment["WHEEL_NOTIFICATIONS"] = "off"
        app.launch()
        let space = app.buttons["space tones"]
        XCTAssertTrue(space.waitForExistence(timeout: 40), "home lists tones once paired")
        XCTAssertFalse(says(space), "nothing plays yet")

        // The browser page plays: marked from home, not in the list while it is the shown page.
        space.tap()
        toggleTone()
        app.panesOpener.tap()
        let row = app.buttons["pane row \(browser)"]
        XCTAssertTrue(row.waitForExistence(timeout: 5), "the panes list has the browser's row")
        XCTAssertFalse(says(row), "the shown pane is not marked, has '\(row.value ?? "nil")'")

        // Another page shows: the browser's row is marked.
        app.buttons["pane row \(web)"].tap()
        app.panesOpener.tap()
        XCTAssertTrue(waitUntil { self.says(row) }, "the playing pane off screen is marked, has '\(row.value ?? "nil")'")
        shot("list")
        XCTAssertFalse(says(app.buttons["pane row \(web)"]), "the silent one is not")
        row.tap()

        app.pageBack.tap()
        XCTAssertTrue(waitUntil { self.says(space) }, "home marks the space, has '\(space.value ?? "nil")'")
        // It keeps playing while home shows.
        Thread.sleep(forTimeInterval: 5)
        XCTAssertTrue(says(space), "the space is still marked 5 s later")
        shot("home")
        let folds = app.buttons["collapse Main"]
        folds.tap()
        XCTAssertTrue(waitUntil { !space.exists }, "Main collapsed")
        shot("home-folded")
        folds.tap()
        XCTAssertTrue(space.waitForExistence(timeout: 5), "Main expanded")

        // The tone stops: the mark goes.
        space.tap()
        toggleTone()
        app.pageBack.tap()
        XCTAssertTrue(waitUntil { space.exists && !self.says(space) }, "a silent space is not marked, has '\(space.value ?? "nil")'")

        // The artifact page plays: its space is marked from home.
        space.tap()
        app.panesOpener.tap()
        app.buttons["pane row \(web)"].tap()
        toggleTone()
        app.pageBack.tap()
        XCTAssertTrue(waitUntil { self.says(space) }, "home marks the space for its artifact page, has '\(space.value ?? "nil")'")
        shot("home-artifact")
    }

    /// Taps the shown page's button: the pager keeps its neighbours' pages in the tree.
    private func toggleTone() {
        let tones = app.webViews.buttons.matching(NSPredicate(format: "label == 'tone'"))
        XCTAssertTrue(waitUntil { tones.allElementsBoundByIndex.contains { $0.isHittable } }, "the page's button shows")
        tones.allElementsBoundByIndex.first { $0.isHittable }?.tap()
        Thread.sleep(forTimeInterval: 1)
    }

    private func says(_ element: XCUIElement) -> Bool {
        element.exists && (element.value as? String ?? "").contains("playing sound")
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
        Thread.sleep(forTimeInterval: 1)
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/sound-\(name).png"))
    }
}
