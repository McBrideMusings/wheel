import XCTest

/// Swaps a drawn Mermaid diagram with its source and back, against a wheeld that
/// `.claude/skills/project-verify/tools/ios-diagram-source.sh` set up. The test writes
/// `<sync>/step-<name>` after each step and waits for `ack-<name>`.
final class DiagramSourceUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() { continueAfterFailure = false }

    func testADiagramShowsItsSourceAndBack() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let app = XCUIApplication.paired(pair)
        app.launch()
        app.openSpace()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }

        let source = app.buttons["Show the source"].firstMatch
        XCTAssertTrue(source.waitForExistence(timeout: 180), "a drawn diagram offers its source")
        sync("drawn")
        source.tap()
        let diagram = app.buttons["Show the diagram"].firstMatch
        XCTAssertTrue(diagram.waitForExistence(timeout: 10), "the button now offers the diagram")
        sync("source")
        diagram.tap()
        XCTAssertTrue(source.waitForExistence(timeout: 10), "and back")
        sync("back")
    }

    private func sync(_ name: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(name)", contents: nil)
        let ack = "\(dir)/ack-\(name)"
        for _ in 0..<600 where !FileManager.default.fileExists(atPath: ack) { Thread.sleep(forTimeInterval: 0.25) }
    }
}
