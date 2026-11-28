import XCTest

/// Drives the pane pill (wheel-grl9.2.1) with real taps, against a wheeld that
/// `.claude/skills/project-verify/tools/ios-pane-pill.sh` set up: one space whose grid holds an agent, a terminal, a
/// browser and an artifact pane, in that order. The script passes `WHEEL_PAIR_JSON`, `WHEEL_SYNC_DIR`, `WHEEL_SHOTS`
/// and `WHEEL_PANES` (the four pane ids in page order) as TEST_RUNNER_ variables; at each step the test writes
/// `<sync>/step-<name>` and waits for the script's `<sync>/ack-<name>`.
@MainActor
final class PanePillUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    func testPanePill() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let panes = try XCTUnwrap(env["WHEEL_PANES"], "WHEEL_PANES").split(separator: ",").map(String.init)
        XCTAssertEqual(panes.count, 4)
        app = .paired(pair)
        app.launch()
        allowNotifications()
        XCTAssertTrue(app.buttons["mode"].waitForExistence(timeout: 40), "the title shows once paired")

        let pill = any("pane pill")
        XCTAssertTrue(pill.waitForExistence(timeout: 15), "the pane pill shows")
        let item = { (id: String) in self.app.buttons["pill item \(id)"] }
        XCTAssertTrue(waitUntil { panes.allSatisfy { item($0).exists } }, "one item per pane")
        XCTAssertTrue(item(panes[0]).isSelected, "the first page's item is filled")

        // Case 1: the same rect on the chat, terminal, browser and artifact pages, each reached by a tap on its item.
        let screens = ["chat", "terminal", "browser", "artifact"]
        var rects: [String: CGRect] = [:]
        let plus = app.buttons["new pane"]
        for (i, id) in panes.enumerated() {
            item(id).tap()
            XCTAssertTrue(waitUntil { item(id).isSelected }, "a tap on \(screens[i])'s item shows its page")
            Thread.sleep(forTimeInterval: 1)
            rects[screens[i]] = pill.frame.union(plus.frame)
            shot(screens[i])
            sync("page-\(i + 1)")
        }
        let first = try XCTUnwrap(rects["chat"])
        for screen in screens {
            XCTAssertEqual(rects[screen], first, "the pill sits at the chat's rect on the \(screen) page")
        }
        // The drawn position and size are the app's own (phone.log's `pane pill at` line, checked by the script): an
        // item's accessibility frame is its hit area, which reaches past what it draws.
        print("pill rect \(first) on \(screens.joined(separator: ", "))")

        // A swipe moves the selected item: from the artifact page back to the browser's.
        app.swipeRight()
        XCTAssertTrue(waitUntil { item(panes[2]).isSelected }, "a swipe right selects the browser's item")
        item(panes[0]).tap()
        XCTAssertTrue(waitUntil { item(panes[0]).isSelected })
        sync("swiped")

        // Case 2: with the terminal's page shown, the script makes the agent ask. Its item carries the orange dot.
        item(panes[1]).tap()
        XCTAssertTrue(waitUntil { item(panes[1]).isSelected })
        sync("needs-you")
        XCTAssertTrue(waitUntil { (item(panes[0]).value as? String) == "needs you" }, "the agent's item has the dot, have '\(item(panes[0]).value as? String ?? "nil")'")
        XCTAssertEqual(item(panes[1]).value as? String ?? "", "", "the terminal's item has none")
        shot("needs-you")
        sync("dotted")

        // Case 4: each item's hit area reaches 44pt: its frame (the hit area) is at least 44 each way, and a tap 7pt
        // under the drawn 28pt item, 1pt inside the hit area's bottom, still selects it.
        for id in panes {
            let hit = item(id).frame
            print("hit area of \(id): \(hit)")
            XCTAssertGreaterThanOrEqual(hit.width, 44, "\(id)'s hit area is 44 wide")
            XCTAssertGreaterThanOrEqual(hit.height, 44, "\(id)'s hit area is 44 tall")
        }
        let below = item(panes[3]).coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 1)).withOffset(CGVector(dx: 0, dy: -1))
        below.tap()
        XCTAssertTrue(waitUntil { item(panes[3]).isSelected }, "a tap 7pt under the artifact's drawn item selects it")
        let above = item(panes[2]).coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0)).withOffset(CGVector(dx: 0, dy: 1))
        above.tap()
        XCTAssertTrue(waitUntil { item(panes[2]).isSelected }, "a tap 7pt over the browser's drawn item selects it")
        // A tap 1pt inside an item's drawn right edge selects that item, not its neighbour: the hit area reaches 2pt past
        // the drawn 40pt item, so the drawn edge is 2pt in from the frame's.
        let edge = item(panes[1]).coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 0.5)).withOffset(CGVector(dx: -3, dy: 0))
        edge.tap()
        XCTAssertTrue(waitUntil { item(panes[1]).isSelected }, "a tap at the terminal item's right edge selects the terminal, not the browser")
        XCTAssertEqual(item(panes[0]).frame.width, 44, accuracy: 0.5, "the hit area is 44 wide")
        item(panes[2]).tap()
        XCTAssertTrue(waitUntil { item(panes[2]).isSelected })
        sync("hit-area")

        // Case 5: + opens the new-pane menu; Terminal makes a terminal pane right of the shown one, and its page shows.
        item(panes[0]).tap()
        XCTAssertTrue(waitUntil { item(panes[0]).isSelected })
        plus.tap()
        let terminal = app.buttons["new pane terminal"]
        XCTAssertTrue(terminal.waitForExistence(timeout: 5), "the menu offers Terminal")
        XCTAssertTrue(app.buttons["new pane browser"].exists, "and Browser")
        XCTAssertTrue(app.buttons["new pane artifact"].exists, "and Artifact…")
        shot("menu")
        terminal.tap()
        let items = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'pill item '"))
        XCTAssertTrue(waitUntil { items.count == 5 }, "a fifth item, have \(items.count)")
        let made = items.element(boundBy: 1)
        XCTAssertFalse(panes.contains(String(made.identifier.dropFirst("pill item ".count))), "the new pane is second, beside the agent")
        XCTAssertTrue(waitUntil { made.isSelected }, "the new pane's page shows")
        shot("made")
        sync("made")

        // Case 3: the pill hides while the keyboard is up, and comes back when it goes down.
        item(panes[0]).tap()
        XCTAssertTrue(waitUntil { item(panes[0]).isSelected })
        Thread.sleep(forTimeInterval: 1)
        let before = pill.frame.union(plus.frame)
        let composer = shown(app.textViews)
        composer.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5), "the composer raised the keyboard")
        XCTAssertTrue(waitUntil { !pill.exists }, "the pill hides while the keyboard is up")
        XCTAssertFalse(plus.exists, "the + hides with it")
        shot("keyboard")
        sync("keyboard-up")
        // A drag down the transcript hides the keyboard (ModeUITests drives the same gesture).
        let transcript = shown(app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH 'agent pane '")))
        transcript.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.2))
            .press(forDuration: 0.05, thenDragTo: transcript.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.55)))
        XCTAssertTrue(waitGone(app.keyboards.firstMatch), "the keyboard went down")
        XCTAssertTrue(waitUntil { pill.exists }, "the pill is back")
        XCTAssertEqual(pill.frame.union(plus.frame), before, "back at its rect")
        sync("keyboard-down")

        // Whether the top bar's own ⋯ menu also raises a keyboard after the composer had it (printed for the report).
        let paneMenu = app.buttons["Pane menu"].firstMatch
        if paneMenu.exists {
            paneMenu.tap()
            Thread.sleep(forTimeInterval: 1.5)
            print("pane menu after the composer's keyboard: keyboard \(app.keyboards.firstMatch.exists ? "up" : "down")")
            shot("pane-menu-after-keyboard")
        }
    }

    private func any(_ id: String) -> XCUIElement { app.descendants(matching: .any)[id].firstMatch }

    private func shown(_ q: XCUIElementQuery) -> XCUIElement { q.allElementsBoundByIndex.first { $0.isHittable } ?? q.firstMatch }

    private func waitUntil(_ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(15)
        while Date() < deadline {
            if condition() { return true }
            Thread.sleep(forTimeInterval: 0.25)
        }
        return condition()
    }

    private func waitGone(_ element: XCUIElement) -> Bool { waitUntil { !element.exists } }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        let png = XCUIScreen.main.screenshot().pngRepresentation
        try? png.write(to: URL(fileURLWithPath: "\(dir)/pill-\(name).png"))
    }

    private func sync(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
        let ack = "\(dir)/ack-\(step)"
        let deadline = Date().addingTimeInterval(90)
        while !FileManager.default.fileExists(atPath: ack) && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ack), "the script acknowledged \(step)")
    }

    private func allowNotifications() {
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }
    }
}
