import XCTest

/// Taps a reply's task box and lettered option against a wheeld that
/// `.claude/skills/project-verify/tools/ios-chat-marks.sh` set up. The test writes
/// `<sync>/step-<name>` after each step and waits for `ack-<name>`.
final class ChatMarksUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() { continueAfterFailure = false }

    func testABoxAndAnOptionFillTheComposer() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let app = XCUIApplication.paired(pair)
        app.launch()
        app.openSpace()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }

        // Textual's own links: the identifier is the address. The link menu has no target on these.
        let box = app.links.matching(NSPredicate(format: "identifier BEGINSWITH 'wheel://tick/'")).firstMatch
        let option = app.links.matching(identifier: "wheel://pick/7A").firstMatch
        if !box.waitForExistence(timeout: 180) { dump(app) }
        XCTAssertTrue(box.exists, "the box is a link")
        box.tap()
        XCTAssertTrue(option.waitForExistence(timeout: 10), "the option is a link")
        option.tap()
        sync("filled")
        box.tap()
        sync("unticked")
    }

    private func dump(_ app: XCUIApplication) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        try? app.debugDescription.write(toFile: "\(dir)/tree.txt", atomically: true, encoding: .utf8)
    }

    private func sync(_ name: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(name)", contents: nil)
        let ack = "\(dir)/ack-\(name)"
        for _ in 0..<600 where !FileManager.default.fileExists(atPath: ack) { Thread.sleep(forTimeInterval: 0.25) }
    }
}
