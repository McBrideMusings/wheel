import XCTest

/// Drives a browser pane with real drags against a wheeld that
/// `.claude/skills/project-verify/tools/ios-browser-drag.sh` set up: one space whose first grid
/// pane is a browser on a page that records how far a finger moved, and a second grid pane that is
/// an agent. Sideways drags on the browser page reach the page and leave the pane where it is; a
/// drag along the header, and one on the agent page, still change pane. A swipe up on the header
/// tucks it and a tap on the label brings it back; a tap on the pane's name opens the panel, whose
/// bookmark opens its page; a finger's scroll of a tall page tucks and returns the header. Then, a
/// page per rule, a sideways drag stays with the page only where the spot under it uses it. At each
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
        let title = app.pageTitle
        XCTAssertTrue(title.waitForExistence(timeout: 20), "the browser's header shows")
        sync("loaded")

        // Right to left across the middle of the page: the page takes it, the pane stays.
        drag(from: 0.85, to: 0.15, dy: 0.5)
        holdPages("[grid] grid")
        sync("dragged-left")

        // Left to right from the screen's edge: no pane change and no going back.
        drag(from: 0.01, to: 0.85, dy: 0.5)
        holdPages("[grid] grid")
        sync("dragged-from-edge")

        // A sideways drag along the header still changes pane: it is the strip a page cannot take.
        let origin = app.coordinate(withNormalizedOffset: .zero)
        let row = title.frame.midY
        let startX = title.frame.maxX - 12
        origin.withOffset(CGVector(dx: startX, dy: row))
            .press(forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: startX - 160, dy: row)),
                   withVelocity: .fast, thenHoldForDuration: 0)
        expectPages("grid [grid]")
        sync("top-bar")

        // A page that is not a browser still swipes.
        drag(from: 0.15, to: 0.85, dy: 0.4)
        expectPages("[grid] grid")
        sync("agent-swipe")

        // The browser is the first page: a drag right along its header leaves the space.
        let left = app.coordinate(withNormalizedOffset: .zero)
        XCTAssertTrue(title.waitForExistence(timeout: 10), "the header is out")
        let height = title.frame.midY
        left.withOffset(CGVector(dx: title.frame.minX + 12, dy: height))
            .press(forDuration: 0.05, thenDragTo: left.withOffset(CGVector(dx: title.frame.minX + 320, dy: height)),
                   withVelocity: .fast, thenHoldForDuration: 0)
        XCTAssertTrue(app.descendants(matching: .any)["pages"].waitForNonExistence(timeout: 10), "a header swipe right on the first page goes home")
        app.openSpace()
        expectPages("[grid] grid")

        // A swipe up on the header tucks it, and a tap on the label brings it back.
        let label = app.buttons["browser-show-header"]
        XCTAssertTrue(title.waitForExistence(timeout: 10), "the header is out")
        title.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            .press(forDuration: 0.05, thenDragTo: title.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: -1)),
                   withVelocity: .fast, thenHoldForDuration: 0)
        XCTAssertTrue(label.waitForExistence(timeout: 5), "a swipe up on the header tucks it into the label")
        shot("tucked")
        sync("tucked")
        label.tap()
        XCTAssertTrue(title.waitForExistence(timeout: 5), "a tap on the label brings the header back")

        // A tap on the ⋯ opens the panel; its bookmark takes the phone to a tall page.
        app.paneMenu.tap()
        XCTAssertTrue(app.textFields["browser-address"].waitForExistence(timeout: 5), "the panel shows the address")
        for id in ["browser-back", "browser-forward", "browser-reload", "browser-home", "browser-open-external"] {
            XCTAssertTrue(app.buttons[id].exists, "the panel shows \(id)")
        }
        let mark = app.buttons["browser-bookmark-0"]
        XCTAssertTrue(mark.waitForExistence(timeout: 10), "the panel lists the bookmark")
        shot("panel")
        sync("panel")
        mark.tap()
        sync("tall")
        drag(x: 0.5, fromY: 0.65, toY: 0.25)
        XCTAssertTrue(label.waitForExistence(timeout: 5), "a scroll down tucks the header")
        sync("scrolled-down")
        drag(x: 0.5, fromY: 0.35, toY: 0.7)
        XCTAssertTrue(title.waitForExistence(timeout: 5), "a scroll up brings it back")
        sync("scrolled-up")
        shot("header")

        // Who gets a sideways drag, by what is under the finger: (page, keeps a finger moving left, keeps one moving right).
        let cases: [(String, Bool, Bool)] = [
            ("plain", false, false), ("pany", true, true), ("mid", true, true), ("start", true, false), ("end", false, true),
            ("range", true, true), ("onstart", true, true), ("onmove", true, true),
        ]
        let framed = cases.map { ("frame-\($0.0)", $0.1, $0.2) }
        // A long press then a drag selects; a drag from the end of a selection moves its handle.
        for name in ["press", "handle"] {
            sync("case-\(name)")
            app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: name == "press" ? 0.3 : 0.5))
                .press(forDuration: name == "press" ? 1 : 0.05,
                       thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.15, dy: name == "press" ? 0.3 : 0.5)),
                       withVelocity: .fast, thenHoldForDuration: 0)
            holdPages("[grid] grid")
            sync("done-\(name)")
        }
        // A tap the page answers late, on a spot that keeps drags, says nothing about the next touch.
        sync("case-late")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3)).tap()
        Thread.sleep(forTimeInterval: 2)
        drag(from: 0.85, to: 0.15, dy: 0.7)
        expectPages("grid [grid]")
        drag(from: 0.15, to: 0.85, dy: 0.4)
        expectPages("[grid] grid")
        sync("done-late")

        for (name, keepsLeft, keepsRight) in cases + framed + [("frame-held", true, true), ("busy", false, false)] {
            sync("case-\(name)")
            // From the thumb, which the drags below then find at either end.
            if name.hasSuffix("range") {
                drag(from: 0.5, to: 0.85, dy: 0.5)
                holdPages("[grid] grid")
            }
            // What the page does not keep goes first: a drag it keeps may scroll it away from the case.
            let order = keepsLeft && !keepsRight ? [false, true] : [true, false]
            for left in order {
                drag(from: left ? 0.85 : 0.15, to: left ? 0.15 : 0.85, dy: 0.5)
                if left ? keepsLeft : keepsRight {
                    holdPages("[grid] grid")
                } else if left {
                    expectPages("grid [grid]")
                    drag(from: 0.15, to: 0.85, dy: 0.4)
                    expectPages("[grid] grid")
                } else {
                    XCTAssertTrue(app.descendants(matching: .any)["pages"].waitForNonExistence(timeout: 10), "\(name): a swipe right goes home")
                    app.openSpace()
                    expectPages("[grid] grid")
                }
            }
            sync("done-\(name)")
        }
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        // Past the popover's and the header's animations.
        Thread.sleep(forTimeInterval: 1)
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/\(name).png"))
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
