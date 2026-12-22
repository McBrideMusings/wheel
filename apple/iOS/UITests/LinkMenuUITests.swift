import XCTest

/// Drives a reply's link menu with real presses against a wheeld that
/// `.claude/skills/project-verify/tools/ios-link-menu.sh` set up: a fake agent echoing a web link
/// and a file link. The test writes `<sync>/step-<name>` after each step and waits for `ack-<name>`.
final class LinkMenuUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() { continueAfterFailure = false }

    func testLongPressOnALinkOpensItsMenu() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let app = XCUIApplication.paired(pair)
        app.launch()
        app.openSpace()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }

        let targets = app.links.matching(identifier: "reply link")
        let web = targets.matching(NSPredicate(format: "label == %@", "https://example.com/page")).firstMatch
        if !web.waitForExistence(timeout: 180) { dump(app) }
        XCTAssertTrue(web.exists, "the web link has its own target")
        web.press(forDuration: 1.2)
        let copyLink = app.buttons["Copy link"]
        if !copyLink.waitForExistence(timeout: 10) { dump(app) }
        XCTAssertTrue(copyLink.exists, "a long press on a link opens the link's menu")
        XCTAssertFalse(app.buttons["Copy message"].exists, "not the message's menu")
        XCTAssertTrue(app.buttons["Attach as context"].exists)
        XCTAssertTrue(app.buttons["Open in Default Browser"].exists)
        sync("web")
        copyLink.tap()
        XCTAssertTrue(copyLink.waitForNonExistence(timeout: 10))

        // Every shape a reply draws a link in has its target: a list item, a table cell, and a
        // link wrapped over two lines, which has one per line.
        func target(_ url: String) -> XCUIElementQuery { targets.matching(NSPredicate(format: "label == %@", url)) }
        for url in ["https://example.com/in-list", "https://example.com/in-table"] {
            if !target(url).firstMatch.waitForExistence(timeout: 10) { dump(app) }
            XCTAssertTrue(target(url).firstMatch.exists, url)
        }
        let long = "https://example.com/a/very/long/path/that/has/to/wrap/onto/a/second/line/of/the/phone"
        XCTAssertGreaterThanOrEqual(target(long).count, 2, "a wrapped link has a target on each line")
        target("https://example.com/in-table").firstMatch.press(forDuration: 1.2)
        XCTAssertTrue(copyLink.waitForExistence(timeout: 10), "a table cell's link opens its menu")
        XCTAssertFalse(app.buttons["Copy message"].exists)
        copyLink.tap()
        XCTAssertTrue(copyLink.waitForNonExistence(timeout: 10))

        let file = targets.matching(NSPredicate(format: "label ENDSWITH %@", "/proj/notes.md")).firstMatch
        XCTAssertTrue(file.waitForExistence(timeout: 10), "the file link has its own target")
        file.press(forDuration: 1.2)
        XCTAssertTrue(app.buttons["Attach as context"].waitForExistence(timeout: 10), "the file link's menu opens")
        XCTAssertFalse(app.buttons["Copy message"].exists, "not the message's menu")
        // The reply's own copy button is also "Copy"; the menu's row is the wide one.
        let rows = app.buttons.matching(NSPredicate(format: "label == %@", "Copy")).allElementsBoundByIndex
        let copy = try XCTUnwrap(rows.first { $0.frame.width > 100 }, "a file link offers Copy")
        sync("file")
        copy.tap()
        let relative = app.buttons["Relative path"]
        XCTAssertTrue(relative.waitForExistence(timeout: 10))
        relative.tap()
        XCTAssertTrue(relative.waitForNonExistence(timeout: 10))

        // Beside the links, the message's own menu as before.
        let words = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "echo:")).firstMatch
        XCTAssertTrue(words.waitForExistence(timeout: 10), "the reply's text")
        words.coordinate(withNormalizedOffset: CGVector(dx: 0.02, dy: 0.1)).press(forDuration: 1.2)
        if !app.buttons["Copy message"].waitForExistence(timeout: 10) { dump(app) }
        XCTAssertTrue(app.buttons["Copy message"].exists, "a long press elsewhere opens the message menu")
        sync("message")

        // A tap still follows the link.
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.7)).tap()
        XCTAssertTrue(app.buttons["Copy message"].waitForNonExistence(timeout: 10))
        web.tap()
        sync("tap")
    }

    private func dump(_ app: XCUIApplication) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        try? app.debugDescription.write(toFile: "\(dir)/tree.txt", atomically: true, encoding: .utf8)
    }

    private func sync(_ name: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(name)", contents: nil)
        let ack = "\(dir)/ack-\(name)"
        for _ in 0..<600 where !FileManager.default.fileExists(atPath: ack) { Thread.sleep(forTimeInterval: 0.25) }
    }
}
