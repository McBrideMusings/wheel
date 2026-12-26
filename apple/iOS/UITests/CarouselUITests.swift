import XCTest

/// Drives the carousel's pages with real swipes and taps, against a wheeld that
/// `.claude/skills/project-verify/tools/ios-carousel.sh` set up: one space with two grid panes, one
/// popped-out window of two panes and two backgrounded panes. The script passes `WHEEL_PAIR_JSON`,
/// `WHEEL_SYNC_DIR`, `WHEEL_SHOTS` and `WHEEL_TRAY` (the backgrounded pane ids, comma-separated, in
/// tray order) as TEST_RUNNER_ variables; at each step the test writes `<sync>/step-<name>` and waits
/// for the script's `<sync>/ack-<name>`, so the script checks wheeld between steps.
@MainActor
final class CarouselUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    func testCarousel() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let tray = try XCTUnwrap(env["WHEEL_TRAY"], "WHEEL_TRAY").split(separator: ",").map(String.init)
        app = .paired(pair)
        app.launch()
        allowNotifications()
        app.openSpace()

        // Grid panes in reading order, then the popped window's: two grid pages, two popped pages with rings, then the tray page.
        expectPages("[grid] grid popped popped tray")
        shot("grid-page")
        // Right from the first page: a short slow drag springs back, a long one goes home.
        let pager = app.descendants(matching: .any)["pages"]
        let from = app.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.4))
        from.press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.35, dy: 0.4)),
                   withVelocity: .slow, thenHoldForDuration: 0.3)
        expectPages("[grid] grid popped popped tray")
        from.press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.4)),
                   withVelocity: .slow, thenHoldForDuration: 0.3)
        XCTAssertTrue(pager.waitForNonExistence(timeout: 10), "a swipe right from the first page goes home")
        shot("swiped-home")
        app.openSpace()
        expectPages("[grid] grid popped popped tray")

        // Voice mode over the first page keeps a swipe right: it is drawn with no audio, on a relaunch.
        app.terminate()
        app.launchEnvironment["WHEEL_VOICE_SHOT"] = "listening"
        app.relaunchFromKeychain()
        app.openSpace()
        let layer = app.descendants(matching: .any)["voice layer"].firstMatch
        XCTAssertTrue(layer.waitForExistence(timeout: 10), "voice mode covers the agent page")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.4))
            .press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.4)),
                   withVelocity: .fast, thenHoldForDuration: 0)
        Thread.sleep(forTimeInterval: 2)
        XCTAssertTrue(layer.exists, "a swipe right on voice mode did not go home")
        app.terminate()
        app.launchEnvironment["WHEEL_VOICE_SHOT"] = nil
        app.relaunchFromKeychain()
        app.openSpace()
        expectPages("[grid] grid popped popped tray")
        sync("page-1")

        // A web pane keeps a sideways drag on its canvas and passes one on its plain page to the pager.
        swipeLeft()
        expectPages("grid [grid] popped popped tray")
        sync("web-pane")
        for (from, to) in [(0.85, 0.15), (0.15, 0.85)] {
            swipe(from: from, to: to, dy: 0.3)
            Thread.sleep(forTimeInterval: 2)
            expectPages("grid [grid] popped popped tray")
        }
        swipe(from: 0.85, to: 0.15, dy: 0.7)
        expectPages("grid grid [popped] popped tray")
        swipeRight()
        expectPages("grid [grid] popped popped tray")
        swipe(from: 0.15, to: 0.85, dy: 0.7)
        expectPages("[grid] grid popped popped tray")
        for (n, want) in ["grid [grid] popped popped tray", "grid grid [popped] popped tray", "grid grid popped [popped] tray"].enumerated() {
            // The second page is the web pane, whose top half is the canvas that keeps a drag.
            swipe(from: 0.85, to: 0.15, dy: n == 1 ? 0.7 : 0.4)
            expectPages(want)
            if n == 1 { shot("popped-page") }
            sync("page-\(n + 2)")
        }

        // The last page lists the backgrounded panes and nothing else.
        swipeLeft()
        expectPages("grid grid popped popped [tray]")
        let list = app.descendants(matching: .any)["tray list"]
        XCTAssertTrue(list.waitForExistence(timeout: 5), "the last page is the list")
        let rows = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'tray row '"))
        XCTAssertEqual(rows.allElementsBoundByIndex.map { $0.identifier }, tray.map { "tray row \($0)" }, "the rows are the backgrounded panes, in order")
        // A row holds its icon and its title, no status dot: a StatusDot is an element
        // labelled with the status ("Needs you…", "Working", "Idle"…). The ring's look is in the
        // screenshots, which a person reads.
        let statusWords = NSPredicate(format: "label BEGINSWITH 'Needs you' OR label IN {'Stopped', 'Working', 'Done', 'Idle'}")
        for row in rows.allElementsBoundByIndex {
            XCTAssertEqual(row.descendants(matching: .any).matching(statusWords).count, 0, "\(row.identifier) has no status dot")
            XCTAssertFalse(row.label.contains("Needs you") || row.label.contains("Working") || row.label.contains("Idle"), "\(row.identifier) reads '\(row.label)'")
        }
        shot("last-page-list")
        sync("tray-list")

        // A tap opens the pane in place; Back returns to the list.
        app.buttons["tray row \(tray[0])"].tap()
        XCTAssertTrue(app.pageBack.waitForExistence(timeout: 5), "the open pane has a back control")
        XCTAssertEqual(app.pageBack.label, "Close page", "a pane's page closes with an ✕")
        XCTAssertFalse(list.exists, "the list gives way to the pane")
        expectPages("grid grid popped popped [tray]")
        shot("last-page-pane-open")
        sync("tray-open")
        app.pageBack.tap()
        XCTAssertTrue(list.waitForExistence(timeout: 5), "Back shows the list again")
        sync("tray-back")

        // The backgrounded terminal draws the shared page header: its tile and name left-aligned, the panes stack and ⋯.
        app.buttons["tray row \(tray[1])"].tap()
        XCTAssertTrue(app.buttons["panes button"].waitForExistence(timeout: 5), "a terminal's page has the panes stack")
        shot("last-page-terminal-open")
        app.pageBack.tap()
        XCTAssertTrue(list.waitForExistence(timeout: 5), "Back shows the list again")

        // The tray's mark carries the needs-you badge while a backgrounded pane needs the person.
        expectPages("grid grid popped popped [tray!]")
        shot("last-page-needs-you")
        sync("needs-you")

        // The open pane leaving the tray (the script returns it to the grid) gives way to the list.
        app.buttons["tray row \(tray[0])"].tap()
        XCTAssertTrue(app.pageBack.waitForExistence(timeout: 5))
        sync("reopened")
        XCTAssertTrue(list.waitForExistence(timeout: 10), "the open pane left the tray: the list shows")
        XCTAssertEqual(rows.allElementsBoundByIndex.map { $0.identifier }, ["tray row \(tray[1])"])
        // The returned pane is a third grid page, and the phone stays on the last page.
        expectPages("grid grid grid popped popped [tray]")
        sync("left-tray")

        // With no backgrounded pane there is no last page (the script returns the last one).
        let pages = app.descendants(matching: .any)["pages"]
        XCTAssertTrue(waitUntil { !((pages.value as? String) ?? "tray").contains("tray") }, "no tray mark, have '\(pages.value as? String ?? "nil")'")
        XCTAssertFalse(list.exists, "the last page is gone")
        shot("no-backgrounded")
        sync("no-tray")
    }

    private func expectPages(_ value: String) {
        let pages = app.descendants(matching: .any)["pages"]
        XCTAssertTrue(pages.waitForExistence(timeout: 10), "the pages element is behind the pager")
        XCTAssertEqual(pages.label, "Pages")
        XCTAssertTrue(waitUntil { (pages.value as? String) == value }, "pages read '\(value)', have '\(pages.value as? String ?? "nil")'")
    }

    /// A finger across the middle of the pager, away from the composer and the title.
    private func swipe(from: CGFloat, to: CGFloat, dy: CGFloat = 0.4) {
        let start = app.coordinate(withNormalizedOffset: CGVector(dx: from, dy: dy))
        let end = app.coordinate(withNormalizedOffset: CGVector(dx: to, dy: dy))
        start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .fast, thenHoldForDuration: 0)
    }

    private func swipeLeft() { swipe(from: 0.85, to: 0.15) }
    private func swipeRight() { swipe(from: 0.15, to: 0.85) }

    /// Polls up to 15 s for `condition`.
    private func waitUntil(_ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(15)
        while Date() < deadline {
            if condition() { return true }
            Thread.sleep(forTimeInterval: 0.25)
        }
        return condition()
    }

    /// Saves the screen as `<shots>/carousel-<name>-<light|dark>.png`.
    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        let was = XCUIDevice.shared.appearance
        for (theme, look) in [("light", XCUIDevice.Appearance.light), ("dark", .dark)] {
            XCUIDevice.shared.appearance = look
            Thread.sleep(forTimeInterval: 2.0)
            let png = XCUIScreen.main.screenshot().pngRepresentation
            try? png.write(to: URL(fileURLWithPath: "\(dir)/carousel-\(name)-\(theme).png"))
        }
        XCUIDevice.shared.appearance = was
    }

    private func sync(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
        let ack = "\(dir)/ack-\(step)"
        let deadline = Date().addingTimeInterval(60)
        while !FileManager.default.fileExists(atPath: ack) && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ack), "the script acknowledged \(step)")
    }

    private func allowNotifications() {
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }
    }
}
