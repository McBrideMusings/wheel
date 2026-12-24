import XCTest

/// Opens a reply's drawn Mermaid diagram full screen, zooms it and closes it, against a wheeld that
/// `.claude/skills/project-verify/tools/ios-lightbox.sh` set up. The test writes
/// `<sync>/step-<name>` after each step and waits for `ack-<name>`.
final class LightboxUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() { continueAfterFailure = false }

    func testADiagramOpensFullScreenZoomsAndCloses() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let app = XCUIApplication.paired(pair)
        app.launch()
        app.openSpace()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }

        let diagram = app.descendants(matching: .any)["chat-mermaid"].firstMatch
        XCTAssertTrue(diagram.waitForExistence(timeout: 180), "a drawn diagram")
        let place = diagram.frame
        sync("drawn")
        diagram.tap()
        let full = app.descendants(matching: .any)["chat-image-full"].firstMatch
        XCTAssertTrue(full.waitForExistence(timeout: 30), "it opens full screen")
        let fitted = full.frame
        XCTAssertGreaterThan(fitted.width, place.width, "larger than in the chat")
        sync("open")
        full.doubleTap()
        Thread.sleep(forTimeInterval: 1)
        XCTAssertGreaterThan(full.frame.width, fitted.width * 1.5, "a double tap zooms")
        sync("zoomed")
        app.buttons["Close"].firstMatch.tap()
        XCTAssertTrue(full.waitForNonExistence(timeout: 10), "the close button closes it")
        XCTAssertEqual(diagram.frame.minY, place.minY, accuracy: 1, "the conversation is where it was")
        sync("closed")
    }

    private func sync(_ name: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(name)", contents: nil)
        let ack = "\(dir)/ack-\(name)"
        for _ in 0..<600 where !FileManager.default.fileExists(atPath: ack) { Thread.sleep(forTimeInterval: 0.25) }
    }
}
