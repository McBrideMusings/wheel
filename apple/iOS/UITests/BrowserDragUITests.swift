import XCTest

/// Drives a browser pane with real drags against a wheeld that
/// `.claude/skills/project-verify/tools/ios-browser-drag.sh` set up: one space whose first grid
/// pane is a browser on a page that records how far a finger moved, and a second grid pane that is
/// an agent. Sideways drags on the browser page reach the page and leave the pane where it is; a
/// drag along the toolbar, and one on the agent page, still change pane. A swipe down on the toolbar
/// tucks it and a tap on the label brings it back; a finger's scroll of a tall page does both. At each
/// step the test writes `<sync>/step-<name>` and waits for the script's `<sync>/ack-<name>`.
@MainActor
final class BrowserDragUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    func testBrowserKeepsSidewaysDrags() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        app = .paired(pair)
        app.launchEnvironment["WHEEL_NOTIFICATIONS"] = "off"
        app.launch()
        app.openSpace()
        expectPages("[grid] grid")
        XCTAssertTrue(app.buttons["browser-home"].waitForExistence(timeout: 20), "the browser toolbar shows")
        sync("loaded")

        // Right to left across the middle of the page: the page takes it, the pane stays.
        drag(from: 0.85, to: 0.15, dy: 0.5)
        holdPages("[grid] grid")
        sync("dragged-left")

        // Left to right from the screen's edge: no pane change and no going back.
        drag(from: 0.01, to: 0.85, dy: 0.5)
        holdPages("[grid] grid")
        sync("dragged-from-edge")

        // A sideways drag along the toolbar still changes pane: it is the strip a page cannot take.
        let field = app.textFields["browser-address"]
        XCTAssertTrue(field.exists, "the toolbar's URL bar shows")
        let origin = app.coordinate(withNormalizedOffset: .zero)
        let row = field.frame.midY
        let startX = field.frame.maxX - 12
        origin.withOffset(CGVector(dx: startX, dy: row))
            .press(forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: startX - 160, dy: row)),
                   withVelocity: .fast, thenHoldForDuration: 0)
        expectPages("grid [grid]")
        sync("top-bar")

        // A page that is not a browser still swipes.
        drag(from: 0.15, to: 0.85, dy: 0.4)
        expectPages("[grid] grid")
        sync("agent-swipe")

        // A swipe down on the toolbar tucks it, and a tap on the label brings it back.
        let label = app.buttons["browser-show-toolbar"]
        let home = app.buttons["browser-home"]
        XCTAssertTrue(home.waitForExistence(timeout: 10), "the toolbar is out")
        home.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            .press(forDuration: 0.05, thenDragTo: home.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 2.2)),
                   withVelocity: .fast, thenHoldForDuration: 0)
        XCTAssertTrue(label.waitForExistence(timeout: 5), "a swipe down on the toolbar tucks it into the label")
        sync("tucked")
        label.tap()
        XCTAssertTrue(home.waitForExistence(timeout: 5), "a tap on the label brings the toolbar back")

        // The script sends the phone to a tall page: a finger's scroll down tucks the toolbar, a scroll up brings it back.
        sync("tall")
        drag(x: 0.5, fromY: 0.65, toY: 0.25)
        XCTAssertTrue(label.waitForExistence(timeout: 5), "a scroll down tucks the toolbar")
        sync("scrolled-down")
        drag(x: 0.5, fromY: 0.35, toY: 0.7)
        XCTAssertTrue(home.waitForExistence(timeout: 5), "a scroll up brings it back")
        sync("scrolled-up")
    }

    private func drag(x: CGFloat, fromY: CGFloat, toY: CGFloat) {
        app.coordinate(withNormalizedOffset: CGVector(dx: x, dy: fromY))
            .press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: x, dy: toY)),
                   withVelocity: .default, thenHoldForDuration: 0)
    }

    /// A finger across the screen at height `dy` (0 is the top), from `from` to `to` across it.
    private func drag(from: CGFloat, to: CGFloat, dy: CGFloat) {
        let start = app.coordinate(withNormalizedOffset: CGVector(dx: from, dy: dy))
        let end = app.coordinate(withNormalizedOffset: CGVector(dx: to, dy: dy))
        start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .fast, thenHoldForDuration: 0)
    }

    private func pagesValue() -> String {
        app.descendants(matching: .any)["pages"].value as? String ?? "nil"
    }

    private func expectPages(_ value: String) {
        let pages = app.descendants(matching: .any)["pages"]
        XCTAssertTrue(pages.waitForExistence(timeout: 10), "the pages element is behind the pager")
        XCTAssertTrue(waitUntil { pagesValue() == value }, "pages read '\(value)', have '\(pagesValue())'")
    }

    /// The pages read `value` now and still do after the pager would have settled on another page.
    private func holdPages(_ value: String) {
        let deadline = Date().addingTimeInterval(2)
        while Date() < deadline {
            XCTAssertEqual(pagesValue(), value, "the pane did not change")
            Thread.sleep(forTimeInterval: 0.2)
        }
    }

    /// Polls up to 15 s for `condition`.
    private func waitUntil(_ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(15)
        while Date() < deadline {
            if condition() { return true }
            Thread.sleep(forTimeInterval: 0.25)
        }
        return condition()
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
