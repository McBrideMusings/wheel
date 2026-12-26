import XCTest

/// A watched browser pane on the phone (ADR-0083), against a wheeld that
/// `.claude/skills/project-verify/tools/ios-feed.sh` set up and watches: a finger held on the page,
/// then the red frame's Stop Watching. At each step the test writes `<sync>/step-<name>` and waits
/// for the script's `<sync>/ack-<name>`.
@MainActor
final class PaneFeedUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    func testAWatchedPaneIsMarkedAndStopped() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        app = .paired(pair)
        app.launchEnvironment["WHEEL_NOTIFICATIONS"] = "off"
        app.launch()
        app.openSpace()
        XCTAssertTrue(app.buttons["page title"].waitForExistence(timeout: 20), "the browser's header shows")
        sync("ready")
        // Touched once before anyone watches, as a game in play has been. A long hold as a page's
        // first touch while watched is not heard in the simulator (wheel-hbjeb's notes).
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.6)).tap()
        sync("loaded")

        let stop = app.buttons["stop-watching"]
        XCTAssertTrue(stop.waitForExistence(timeout: 20), "a watched pane offers Stop Watching")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.6)).press(forDuration: 3)
        sync("pressed")
        shot("watched")
        stop.tap()
        XCTAssertTrue(stop.waitForNonExistence(timeout: 10), "the frame goes once stopped")
        sync("stopped")
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/feed-\(name).png"))
    }

    private func sync(_ name: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(name)", contents: nil)
        let ack = "\(dir)/ack-\(name)"
        let end = Date().addingTimeInterval(120)
        while !FileManager.default.fileExists(atPath: ack), Date() < end { Thread.sleep(forTimeInterval: 0.25) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ack), "the script acknowledged \(name)")
    }
}
