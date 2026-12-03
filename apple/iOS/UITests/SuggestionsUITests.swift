import XCTest

/// Taps a suggested-reply chip (wheel-grl9.2.14) against a wheeld that
/// `.claude/skills/project-verify/tools/ios-suggestions.sh` set up: agent A's last reply ends with an ```agents block naming
/// agent B and a ```suggestions block. The test writes `<sync>/step-<name>` after each step and waits for `<sync>/ack-<name>`.
final class SuggestionsUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() { continueAfterFailure = false }

    func testChipSendsReply() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let paneB = try XCTUnwrap(env["WHEEL_PANE_B"], "WHEEL_PANE_B")
        let app = XCUIApplication.paired(pair)
        app.launch()
        app.openSpace()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }

        let chip = app.buttons["suggestion Yes, push it"]
        XCTAssertTrue(chip.waitForExistence(timeout: 60), "the reply's suggestions draw as chips")
        XCTAssertEqual(app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'suggestion '")).count, 3, "one chip per suggested reply")
        XCTAssertTrue(app.buttons["agent row \(paneB)"].exists, "the agents block draws a row for B")
        let fence = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'suggestions'")).count
        XCTAssertEqual(fence, 0, "the suggestions block never shows in the reply")
        Thread.sleep(forTimeInterval: 2)
        sync("chips")
        let field = app.textViews.firstMatch
        field.tap()
        field.typeText("also check the migration")
        chip.tap()
        sync("tapped")
        XCTAssertEqual(field.value as? String, "also check the migration", "a chip leaves the typed draft in the box")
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
