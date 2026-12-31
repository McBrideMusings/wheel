import XCTest

/// Real swipes over a terminal pane's page, against the wheeld that
/// `.claude/skills/project-verify/tools/ios-terminal-swipe.sh` set up: an agent, a terminal and an agent.
@MainActor
final class TerminalSwipeUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    func testTerminalSwipe() throws {
        app = .paired(try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON"))
        app.launch()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }
        app.openSpace()
        expectPages("[grid] grid grid")
        swipe(from: 0.85, to: 0.15)
        expectPages("grid [grid] grid")
        // A new shell, with no history to scroll.
        sync("fresh")
        sidewaysAndBack()
        sync("on-terminal")

        // Up and down stays the terminal's.
        drag(from: CGVector(dx: 0.5, dy: 0.3), to: CGVector(dx: 0.52, dy: 0.6))
        Thread.sleep(forTimeInterval: 2)
        expectPages("grid [grid] grid")
        sync("scrolled")

        // Sideways changes pane, both ways.
        swipe(from: 0.85, to: 0.15)
        expectPages("grid grid [grid]")
        swipe(from: 0.15, to: 0.85)
        expectPages("grid [grid] grid")
        sync("back-on-terminal")
        swipe(from: 0.15, to: 0.85)
        expectPages("[grid] grid grid")
        swipe(from: 0.85, to: 0.15)
        expectPages("grid [grid] grid")

        // A full-screen program that leaves the mouse alone.
        sync("full-screen")
        sidewaysAndBack()

        // Selected text keeps the drag, which extends it.
        sync("select")
        let word = app.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.4))
        word.doubleTap()
        XCTAssertTrue(app.menuItems["Copy"].waitForExistence(timeout: 5) || app.buttons["Copy"].exists, "a double tap selects a word")
        drag(from: CGVector(dx: 0.3, dy: 0.4), to: CGVector(dx: 0.9, dy: 0.4))
        Thread.sleep(forTimeInterval: 2)
        expectPages("grid [grid] grid")
        sync("selected")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.6, dy: 0.6)).tap()
        Thread.sleep(forTimeInterval: 1)

        // A program that captures the mouse keeps the drag.
        sync("captured")
        swipe(from: 0.85, to: 0.15)
        Thread.sleep(forTimeInterval: 2)
        expectPages("grid [grid] grid")
        sync("kept")
    }

    private func sidewaysAndBack() {
        swipe(from: 0.85, to: 0.15)
        expectPages("grid grid [grid]")
        swipe(from: 0.15, to: 0.85)
        expectPages("grid [grid] grid")
    }

    private func expectPages(_ value: String) {
        let pages = app.descendants(matching: .any)["pages"]
        XCTAssertTrue(pages.waitForExistence(timeout: 10), "the pages element is behind the pager")
        let deadline = Date().addingTimeInterval(8)
        while (pages.value as? String) != value && Date() < deadline { Thread.sleep(forTimeInterval: 0.25) }
        XCTAssertEqual(pages.value as? String, value)
    }

    private func drag(from: CGVector, to: CGVector) {
        app.coordinate(withNormalizedOffset: from)
            .press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: to), withVelocity: .fast, thenHoldForDuration: 0)
    }

    private func swipe(from: CGFloat, to: CGFloat) {
        drag(from: CGVector(dx: from, dy: 0.4), to: CGVector(dx: to, dy: 0.4))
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
