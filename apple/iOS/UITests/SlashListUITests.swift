import XCTest

/// Types `/` in the agent chat's message box, against a wheeld
/// `.claude/skills/project-verify/tools/ios-slash.sh` set up: one space holding the fake agent's pane, which accepts
/// the commands clear, compact and review.
@MainActor
final class SlashListUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    func testSlashOpensFiltersAndInserts() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        app = .paired(pair)
        app.launch()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow"]
        if allow.waitForExistence(timeout: 5) { allow.tap() }
        app.openSpace()

        let field = app.textViews["composer text"]
        XCTAssertTrue(field.waitForExistence(timeout: 20), "the chat has its message box")
        field.tap()

        field.typeText("/")
        let opened = row("clear").waitForExistence(timeout: 20)
        shot("open")
        XCTAssertTrue(opened, "`/` opens the command list")
        XCTAssertTrue(row("compact").exists && row("review").exists, "every accepted command is listed")
        // The description is joined from the harness's skills in wheeld's agent list.
        XCTAssertTrue(row("compact").label.contains("Summarize the conversation"), "a row says what it does: \(row("compact").label)")
        XCTAssertGreaterThanOrEqual(row("compact").frame.height, 44, "a row is tall enough to tap")

        field.typeText("rev")
        XCTAssertTrue(row("review").exists, "typed letters keep the match")
        XCTAssertFalse(row("clear").exists || row("compact").exists, "and drop the rest")
        row("review").tap()
        XCTAssertEqual(field.value as? String, "/review ", "a tap inserts the command")
        XCTAssertFalse(row("review").exists, "the list closes")

        field.typeText("then /co")
        XCTAssertTrue(row("compact").waitForExistence(timeout: 5), "a command after other words opens the list")
        shot("after-words")
        row("compact").tap()
        XCTAssertEqual(field.value as? String, "/review then /compact ", "the words before it stay")
    }

    private func row(_ name: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: "command \(name)").firstMatch
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/slash-list-\(name).png"))
    }
}
