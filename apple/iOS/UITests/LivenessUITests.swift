import XCTest

/// Opens the pane menu with real taps before and after the wheeld that
/// `.claude/skills/project-verify/tools/ios-liveness-menu.sh` set up stops answering: one space holding one pane. The
/// test writes `<sync>/step-<name>` and waits for `<sync>/ack-<name>`; shots of the open menu go to
/// `<shots>/menu-<state>.png`.
final class LivenessUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!
    private static let asksWheeld = ["Pane info", "Split Right", "Split Down", "Change kind", "Close"]
    private static let phonesOwn = ["Pin", "Settings"]

    override func setUp() { continueAfterFailure = false }

    func testMenuTurnsOffWithASilentServer() throws {
        app = .paired(try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON"))
        app.launch()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }
        app.openSpace()
        XCTAssertTrue(app.paneMenu.waitForExistence(timeout: 40))

        openMenu(shot: "answering")
        for title in Self.asksWheeld + Self.phonesOwn { XCTAssertTrue(app.buttons[title].isEnabled, "\(title) is on") }
        XCTAssertTrue(app.buttons["new pane"].exists)
        // A tap outside closes the menu.
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.1, dy: 0.9)).tap()

        sync("freeze")
        XCTAssertTrue(app.descendants(matching: .any)["server unreachable"].waitForExistence(timeout: 30), "the page says so")
        XCTAssertFalse(app.buttons["new pane"].isEnabled, "the pill's + is off")
        openMenu(shot: "silent")
        for title in Self.asksWheeld { XCTAssertFalse(app.buttons[title].isEnabled, "\(title) is off") }
        for title in Self.phonesOwn { XCTAssertTrue(app.buttons[title].isEnabled, "\(title) stays on") }
    }

    private func openMenu(shot name: String) {
        app.paneMenu.tap()
        XCTAssertTrue(app.buttons["Split Right"].waitForExistence(timeout: 10), "the pane menu opens")
        guard let dir = env["WHEEL_SHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/menu-\(name).png"))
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
