import XCTest

/// Drives home (HANDOFF.md R1) with real taps against a wheeld that `.claude/skills/project-verify/tools/ios-home.sh` set
/// up: session Main = wheel (two agents working, two idle), alpha (agents that will wait) and beta; Mobile = app; Games =
/// chess. The script passes `WHEEL_PAIR_JSON`, `WHEEL_SYNC_DIR` and `WHEEL_SHOTS` as TEST_RUNNER_ variables; at each step
/// the test writes `<sync>/step-<name>` and waits for the script's `<sync>/ack-<name>`.
@MainActor
final class HomeUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    func testHome() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        app = .paired(pair)
        app.launch()
        allowNotifications()

        // The app opens on home: every session of the server, Main's spaces in session order, 52 pt rows or taller.
        let rows = ["wheel", "alpha", "beta"].map { app.buttons["space \($0)"] }
        XCTAssertTrue(rows[0].waitForExistence(timeout: 40), "home lists wheel once paired")
        for session in ["Main", "Mobile", "Games"] {
            XCTAssertTrue(any("session \(session)").exists, "home shows session \(session)")
        }
        XCTAssertTrue(app.buttons["space app"].exists && app.buttons["space chess"].exists, "every session's spaces are listed")
        XCTAssertTrue(rows[0].frame.minY < rows[1].frame.minY && rows[1].frame.minY < rows[2].frame.minY, "Main's spaces in session order")
        XCTAssertGreaterThanOrEqual(rows[0].frame.height, 52, "a home row is at least 52 pt")
        XCTAssertFalse(any("pages").exists, "home is not a space's pages")
        XCTAssertTrue(waitUntil { (rows[0].value as? String) == "working" }, "wheel shows ••• while its agents work, has '\(rows[0].value as? String ?? "nil")'")
        let eye = app.buttons["home agents"]
        XCTAssertEqual(eye.value as? String ?? "", "", "nothing waits: no dot on the eye")
        shot("quiet")
        sync("quiet")

        // Four agents wait, one in Games: alpha's row and the eye carry the orange dot. One finished unseen: a green one too.
        XCTAssertTrue(waitUntil { (rows[1].value as? String) == "needs you" }, "alpha needs you, has '\(rows[1].value as? String ?? "nil")'")
        XCTAssertTrue(waitUntil { (eye.value as? String) == "needs you, done" }, "the eye has both dots, has '\(eye.value as? String ?? "nil")'")
        shot("waiting")
        sync("waiting")

        // ⌄ collapses a session and expands it again.
        app.buttons["collapse Games"].tap()
        XCTAssertTrue(waitUntil { !self.app.buttons["space chess"].exists }, "Games collapsed")
        app.buttons["collapse Games"].tap()
        XCTAssertTrue(app.buttons["space chess"].waitForExistence(timeout: 5), "Games expanded")

        // Search opens focused and narrows every session's spaces as the person types.
        app.buttons["home search"].tap()
        let field = app.textFields["home search field"]
        if !field.waitForExistence(timeout: 5) { print("HIERARCHY " + app.debugDescription) }
        XCTAssertTrue(field.exists)
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5), "the field has the keyboard without a tap")
        app.typeText("alp")
        XCTAssertTrue(waitUntil { !rows[0].exists && !rows[2].exists && rows[1].exists }, "only alpha matches 'alp'")
        shot("search")
        // A session's name finds its spaces, and a word nothing has says so.
        let retype = { (old: String, new: String) in self.app.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: old.count) + new) }
        retype("alp", "games")
        XCTAssertTrue(waitUntil { self.app.buttons["space chess"].exists && !rows[1].exists }, "session Games finds chess")
        retype("games", "zzz")
        XCTAssertTrue(any("no matches").waitForExistence(timeout: 5), "nothing matches 'zzz'")
        retype("zzz", "chess")
        // The agents view is narrowed by the same field.
        app.buttons["home agents"].tap()
        XCTAssertTrue(waitUntil { self.app.staticTexts.matching(identifier: "agent state").count == 1 }, "only chess's agent is listed")
        shot("search-agents")
        app.buttons["home agents"].tap()
        app.buttons["home search"].tap()
        XCTAssertTrue(rows[0].waitForExistence(timeout: 5), "closing search lists every space again")

        // A row opens the space: one header on the page, nothing above it; back returns home.
        rows[1].tap()
        XCTAssertTrue(waitUntil { self.app.pageTitle.label.contains("alpha") }, "the page names alpha, has '\(app.pageTitle.label)'")
        XCTAssertFalse(app.buttons["home agents"].isHittable, "home gave way to the space")
        XCTAssertLessThan(app.pageBack.frame.minY, 80, "the page's own header is the top row")
        shot("space")
        sync("opened")
        app.pageBack.tap()
        XCTAssertTrue(waitUntil { eye.isHittable }, "back goes home")

        // + makes a space in the session and opens it; so does New Session.
        app.buttons["new space Main"].tap()
        XCTAssertTrue(waitUntil { self.app.pageBack.exists && !eye.isHittable }, "the new space opened")
        shot("new-space")
        sync("made")
        app.pageBack.tap()
        XCTAssertTrue(waitUntil { eye.isHittable }, "back goes home")
        app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'host menu '")).firstMatch.tap()
        app.buttons["New Session"].tap()
        let name = app.alerts.textFields.firstMatch
        if !name.waitForExistence(timeout: 5) { print("HIERARCHY " + app.debugDescription) }
        XCTAssertTrue(name.exists, "New Session asks for a name")
        name.tap()
        name.typeText("Fresh")
        app.alerts.buttons["Create"].tap()
        XCTAssertTrue(waitUntil { self.app.pageBack.exists && !eye.isHittable }, "the new session's space opened")
        shot("new-session")
        sync("made-session")
        app.pageBack.tap()
        XCTAssertTrue(waitUntil { eye.isHittable }, "back goes home")

        // The eye switches home to the machine's agents; a needs-you row's request button opens the request, where Allow answers it.
        // Home is still sliding back when the eye first reads hittable, and a tap then lands on a row under it.
        XCTAssertTrue(app.pageBack.waitForNonExistence(timeout: 10), "the space page is gone")
        eye.tap()
        let request = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'request '")).firstMatch
        XCTAssertTrue(request.waitForExistence(timeout: 10), "the agent view shows a needs-you row's request button")
        XCTAssertTrue(app.staticTexts["Needs you"].exists, "the agents are grouped, Needs you first")
        XCTAssertTrue(app.descendants(matching: .any)["working dots"].firstMatch.waitForExistence(timeout: 10), "a working agent's card carries the three dots")
        XCTAssertFalse(app.staticTexts.matching(NSPredicate(format: "label MATCHES '[0-9]+'")).firstMatch.exists, "a heading carries no count")
        let last = app.staticTexts.matching(identifier: "last message").firstMatch
        XCTAssertTrue(last.waitForExistence(timeout: 10), "a working agent's card shows its last message")
        let chess = app.staticTexts.matching(NSPredicate(format: "label == 'chess'")).firstMatch
        XCTAssertTrue(chess.waitForExistence(timeout: 5), "the agent view lists chess's agent, in a session the phone is not showing")
        shot("agents")
        request.tap()
        let allow = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Allow'")).firstMatch
        XCTAssertTrue(allow.waitForExistence(timeout: 10), "the request opens with its answers")
        shot("request")
        allow.tap()
        sync("allowed")
    }

    /// Home keeps its place when a space opens and back returns (wheel-j91c1.1): scrolled until the first rows are off screen,
    /// a row's tap and the page's back, then the same row sits where it was. Script: `ios-home-scroll.sh`.
    func testHomeKeepsScroll() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        app = .paired(pair)
        app.launch()
        allowNotifications()

        let first = app.buttons["space sp01"]
        XCTAssertTrue(first.waitForExistence(timeout: 40), "home lists sp01 once paired")
        let list = any("home")
        for _ in 0..<4 where first.isHittable { list.swipeUp() }
        XCTAssertFalse(first.isHittable, "scrolled until sp01 is off screen")
        let target = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'space sp' AND identifier != 'space sp01'")).allElementsBoundByIndex.first { $0.isHittable }
        let row = try XCTUnwrap(target, "a row is on screen after scrolling")
        let id = row.identifier
        let before = row.frame.minY
        shot("scroll-before")
        row.tap()
        XCTAssertTrue(waitUntil { self.app.pageBack.exists }, "the space opened under its own header")
        app.pageBack.tap()
        let back = app.buttons[id]
        XCTAssertTrue(back.waitForExistence(timeout: 5), "back goes home and lists \(id)")
        Thread.sleep(forTimeInterval: 0.5)
        XCTAssertEqual(back.frame.minY, before, accuracy: 4, "\(id) is where it was")
        XCTAssertFalse(first.isHittable, "sp01 is still off screen")
        shot("scroll-after")
    }

    /// Space rows dragged with a real press and move: reordered, moved to another session by a row and by its header,
    /// dropped on the new session target, and a held press still opening the menu. Script: `ios-home-drag.sh`.
    func testHomeDrag() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        app = .paired(pair)
        app.launch()
        allowNotifications()

        let wheel = app.buttons["space wheel"], alpha = app.buttons["space alpha"], beta = app.buttons["space beta"]
        XCTAssertTrue(wheel.waitForExistence(timeout: 40), "home lists wheel once paired")
        XCTAssertTrue(waitUntil { beta.exists && self.app.buttons["space chess"].exists }, "every space is listed")

        // Held still, the press opens the menu and nothing drags.
        wheel.press(forDuration: 1.2)
        XCTAssertTrue(app.buttons["Rename Space"].waitForExistence(timeout: 5), "a held press opens the space's menu")
        XCTAssertFalse(any("drop new session").exists, "a held press is not a drag")
        shot("drag-menu")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.08)).tap()
        XCTAssertTrue(app.buttons["Rename Space"].waitForNonExistence(timeout: 5), "the menu closed")

        // Within a session: beta above wheel.
        drag(beta, to: wheel.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.15)))
        XCTAssertTrue(waitUntil { beta.frame.minY < wheel.frame.minY && wheel.frame.minY < alpha.frame.minY }, "beta, wheel, alpha")
        shot("drag-reordered")
        sync("reordered")

        // Onto the lower half of another session's row: after it.
        let other = app.buttons["space app"]
        drag(alpha, to: other.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.85)))
        XCTAssertTrue(waitUntil { alpha.frame.minY > other.frame.minY }, "alpha follows app")
        sync("moved")

        // Onto a session's header: to its end.
        drag(app.buttons["space chess"], to: app.staticTexts["Mobile"].coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)))
        sync("headed")

        // Onto the new session target, which takes the bottom bar's place while a row is dragged.
        drag(wheel, to: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.93)))
        let name = app.alerts.textFields.firstMatch
        XCTAssertTrue(name.waitForExistence(timeout: 5), "dropping on the target asks for the session's name")
        name.tap()
        name.typeText("Split")
        app.alerts.buttons["Create"].tap()
        XCTAssertTrue(app.staticTexts["Split"].waitForExistence(timeout: 10), "home lists the new session")
        XCTAssertTrue(app.buttons["home agents"].waitForExistence(timeout: 5), "the bottom bar is back")
        XCTAssertFalse(any("drop new session").exists, "the target left with the drag")
        shot("drag-new-session")
        sync("split")

        // A row released near the foot of a long list, before it scrolls far, lands on the row under it.
        XCTAssertTrue(app.buttons["space more14"].waitForExistence(timeout: 20), "home lists the added spaces")
        let foot = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.83))
        app.buttons["space beta"].coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            .press(forDuration: 0.55, thenDragTo: foot, withVelocity: .slow, thenHoldForDuration: 0.1)
        sync("footed")

        // Held there, the list scrolls.
        let first = app.buttons["space app"]
        let before = first.frame.minY
        first.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            .press(forDuration: 0.55, thenDragTo: foot, withVelocity: .slow, thenHoldForDuration: 3)
        shot("drag-scrolled")
        XCTAssertLessThan(first.frame.minY, before - 100, "a row held near the foot scrolls the list")
        sync("scrolled")
    }

    /// Session headings held and dragged with a real press: the menu's three items, reorder up, down and past a folded
    /// heading, rename, New Space, and Close Session asking about a running command. Script: `ios-home-sessions.sh`.
    func testHomeSessions() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        app = .paired(pair)
        app.launch()
        allowNotifications()

        let main = app.staticTexts["Main"], mobile = app.staticTexts["Mobile"], games = app.staticTexts["Games"]
        XCTAssertTrue(games.waitForExistence(timeout: 40), "home lists the sessions once paired")
        XCTAssertTrue(waitUntil { self.app.buttons["space chess"].exists }, "every space is listed")

        // The hold lands on the heading's empty middle, right of its name.
        middle(of: games).press(forDuration: 1.2)
        XCTAssertTrue(app.buttons["Rename Session"].waitForExistence(timeout: 5), "a held heading opens the session's menu")
        XCTAssertTrue(app.buttons["New Space"].exists && app.buttons["Close Session"].exists)
        XCTAssertFalse(app.buttons["Move Up"].exists, "the heading drags, so the menu has no move")
        shot("menu")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.08)).tap()
        XCTAssertTrue(app.buttons["Rename Session"].waitForNonExistence(timeout: 5), "the menu closed")

        // Up, onto the first heading.
        drag(games, from: middle(of: games), to: middle(of: main))
        XCTAssertTrue(waitUntil { games.frame.minY < main.frame.minY }, "Games is first")
        XCTAssertFalse(any("drop new session").exists, "a heading makes no new session")
        shot("raised")
        sync("raised")

        // Down, onto a row of another session.
        drag(games, from: middle(of: games), to: app.buttons["space app"].coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)))
        XCTAssertTrue(waitUntil { games.frame.minY > mobile.frame.minY }, "Games is last again")
        sync("lowered")

        // Down onto a folded heading: after it.
        app.buttons["collapse Games"].tap()
        XCTAssertTrue(app.buttons["space chess"].waitForNonExistence(timeout: 5), "Games folded")
        drag(main, from: middle(of: main), to: middle(of: games))
        XCTAssertTrue(waitUntil { main.frame.minY > games.frame.minY }, "Main follows the folded Games")
        sync("folded")
        app.buttons["collapse Games"].tap()

        middle(of: mobile).press(forDuration: 1.2)
        app.buttons["Rename Session"].tap()
        let field = app.alerts.textFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 5), "Rename Session asks for the name")
        field.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 10) + "Pocket")
        app.alerts.buttons["Rename"].tap()
        let pocket = app.staticTexts["Pocket"]
        XCTAssertTrue(pocket.waitForExistence(timeout: 10), "home shows the new name")
        sync("renamed")

        middle(of: pocket).press(forDuration: 1.2)
        app.buttons["New Space"].tap()
        XCTAssertTrue(app.pageBack.waitForExistence(timeout: 10), "the new space opened")
        app.pageBack.tap()
        XCTAssertTrue(games.waitForExistence(timeout: 10), "back on home")
        sync("made")

        // chess runs a command, so closing its session asks first.
        middle(of: games).press(forDuration: 1.2)
        app.buttons["Close Session"].tap()
        XCTAssertTrue(app.alerts["Close Games?"].waitForExistence(timeout: 10), "a running command is asked about")
        shot("close")
        app.alerts.buttons["Cancel"].tap()
        sync("kept")
        middle(of: games).press(forDuration: 1.2)
        app.buttons["Close Session"].tap()
        XCTAssertTrue(app.alerts.buttons["Close Session"].waitForExistence(timeout: 10))
        app.alerts.buttons["Close Session"].tap()
        XCTAssertTrue(games.waitForNonExistence(timeout: 10), "Games is gone")
        shot("closed")
        sync("closed")
    }

    /// The screen's middle at the height of `heading`, clear of its name and its buttons.
    private func middle(of heading: XCUIElement) -> XCUICoordinate {
        app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: app.frame.midX, dy: heading.frame.midY))
    }

    private func drag(_ heading: XCUIElement, from start: XCUICoordinate, to target: XCUICoordinate) {
        start.press(forDuration: 0.55, thenDragTo: target, withVelocity: .slow, thenHoldForDuration: 0.6)
    }

    private func drag(_ row: XCUIElement, to target: XCUICoordinate) {
        row.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            .press(forDuration: 0.55, thenDragTo: target, withVelocity: .slow, thenHoldForDuration: 0.6)
    }

    /// Two machines: the chip of the one with a waiting agent carries the orange dot, and the eye a green one for a
    /// finished turn nobody saw. Script: `ios-home-dots.sh`.
    func testHomeDots() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let second = try XCTUnwrap(env["WHEEL_PAIR_SECOND"], "WHEEL_PAIR_SECOND")
        app = .paired("[\(pair),\(second)]")
        app.launch()
        allowNotifications()

        let dev = app.buttons["machine chip dev"], mac = app.buttons["machine chip mac"]
        XCTAssertTrue(dev.waitForExistence(timeout: 40) && mac.waitForExistence(timeout: 40), "a chip for each machine")
        sync("paired")
        let eye = app.buttons["home agents"]
        XCTAssertTrue(waitUntil { (dev.value as? String) == "needs you" }, "dev's chip has the dot")
        XCTAssertEqual(mac.value as? String ?? "", "", "nothing waits on mac: no dot on its chip")
        XCTAssertTrue(waitUntil { (eye.value as? String) == "needs you, done" }, "the eye has both dots, has '\(eye.value as? String ?? "nil")'")
        mac.tap()
        XCTAssertTrue(waitUntil { mac.isSelected }, "mac is shown")
        eye.tap()
        shot("dots")
    }

    private func any(_ id: String) -> XCUIElement { app.descendants(matching: .any)[id] }

    /// Polls up to 15 s for `condition`.
    private func waitUntil(_ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(15)
        while Date() < deadline {
            if condition() { return true }
            Thread.sleep(forTimeInterval: 0.25)
        }
        return condition()
    }

    /// Saves the screen as `<shots>/home-<name>.png`; the app draws home dark only.
    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        Thread.sleep(forTimeInterval: 1.0)
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/home-\(name).png"))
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
