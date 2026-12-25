import XCTest

/// Taps the line under an agent's composer against a wheeld `.claude/skills/project-verify/tools/ios-footer.sh`
/// set up: a git project, first with Wheel's own items, then with the `statusline` plugin's. The test writes
/// `<sync>/step-<name>` and waits for `<sync>/ack-<name>`.
final class FooterUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() { continueAfterFailure = false }

    func testItemsDrawAndPress() throws {
        let app = XCUIApplication.paired(try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON"))
        app.launch()
        app.openSpace()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }

        func button(_ text: String) -> XCUIElement {
            app.buttons.matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch
        }
        let branch = button("trunk")
        XCTAssertTrue(branch.waitForExistence(timeout: 60), "Wheel's own footer has the branch")
        sync("builtin")
        branch.tap()
        sync("copied")

        XCTAssertTrue(button("#7 trunk").waitForExistence(timeout: 90), "the plugin's footer has the pull request")
        sync("plugin")
        // The line scrolls sideways; the login comes first.
        button(".claude").tap()
        sync("pressed")
    }

    private func sync(_ name: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return XCTFail("WHEEL_SYNC_DIR") }
        FileManager.default.createFile(atPath: "\(dir)/step-\(name)", contents: nil)
        let ack = "\(dir)/ack-\(name)"
        let end = Date().addingTimeInterval(300)
        while !FileManager.default.fileExists(atPath: ack) {
            XCTAssertTrue(Date() < end, "no ack for \(name)")
            Thread.sleep(forTimeInterval: 0.2)
        }
    }
}
