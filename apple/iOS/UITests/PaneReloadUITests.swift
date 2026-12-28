import XCTest

/// The ⋯ menu's Reload (ADR-0065) with real taps, against a wheeld that
/// `.claude/skills/project-verify/tools/ios-pane-reload.sh` set up: one space holding a page plugin pane, a script
/// plugin pane, a web pane, its mirror, a browser, an agent, an idle terminal and a terminal running `sleep`. At each
/// step the test writes `<sync>/step-<name>` and waits for `<sync>/ack-<name>`; the script checks what reloaded.
final class PaneReloadUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() { continueAfterFailure = false }

    func testPaneReload() throws {
        app = .paired(try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON"))
        app.launch()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }
        app.openSpace()

        try show("SERVED")
        sync("served-shown")
        openMenu()
        shot("menu-light")
        sync("dark")
        shot("menu-dark")
        reload()
        sync("served")

        try show("SCRIPT")
        XCTAssertTrue(app.buttons["Add one"].waitForExistence(timeout: 20))
        app.buttons["Add one"].tap()
        XCTAssertTrue(app.staticTexts["Count 1"].waitForExistence(timeout: 5))
        openMenu()
        reload()
        XCTAssertTrue(app.staticTexts["Count 0"].waitForExistence(timeout: 10), "the script runs again from the top")

        for pane in ["WEB", "MIRROR", "AGENT", "IDLE"] {
            try show(pane)
            sync("\(pane.lowercased())-shown")
            openMenu()
            reload()
            XCTAssertFalse(app.alerts.firstMatch.waitForExistence(timeout: 2), "\(pane) reloads without asking")
            sync(pane.lowercased())
        }

        try show("BUSY")
        openMenu()
        reload()
        let ask = app.alerts["Reload this pane?"]
        XCTAssertTrue(ask.waitForExistence(timeout: 10), "a running program is asked about")
        XCTAssertTrue(ask.staticTexts["sleep is still running"].exists, "and named")
        shot("ask")
        ask.buttons["Cancel"].tap()
        sync("cancelled")
        openMenu()
        reload()
        app.alerts["Reload this pane?"].buttons["Reload Pane"].tap()
        sync("confirmed")

        try show("BROWSER")
        XCTAssertTrue(app.buttons["Pane menu"].firstMatch.waitForExistence(timeout: 20))
        sync("browser-loading")
        app.paneMenu.tap()
        XCTAssertTrue(app.buttons["Pane info"].waitForExistence(timeout: 10))
        reload()
        sync("browser-reloaded")
        sync("browser-back-loading")
        app.paneMenu.tap()
        XCTAssertTrue(app.buttons["Pane info"].waitForExistence(timeout: 10))
        reload()
        sync("browser-back-reloaded")
        app.paneMenu.tap()
        XCTAssertTrue(app.buttons["Pane info"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.buttons["browser-forward"].isEnabled, "the pages ahead are still there")
        let reloads = app.buttons.matching(NSPredicate(format: "label == 'Reload'")).allElementsBoundByIndex.filter { $0.isHittable }
        XCTAssertEqual(reloads.count, 1, "a browser's own Reload is the only one")
        shot("browser-menu")
    }

    private func show(_ name: String) throws {
        let pane = try XCTUnwrap(env["WHEEL_PANE_\(name)"], name)
        XCTAssertTrue(app.buttons["panes button"].firstMatch.waitForExistence(timeout: 20))
        app.panesOpener.tap()
        let row = app.descendants(matching: .any)["pane row \(pane)"]
        XCTAssertTrue(row.waitForExistence(timeout: 10), "a row for \(name)")
        if !row.isHittable { app.swipeUp() }
        row.tap()
        Thread.sleep(forTimeInterval: 1.5)
    }

    private func openMenu() {
        XCTAssertTrue(app.paneMenu.waitForExistence(timeout: 20))
        app.paneMenu.tap()
        XCTAssertTrue(app.buttons["Pane info"].waitForExistence(timeout: 10), "the menu opens")
    }

    private func reload() {
        let button = app.buttons.matching(NSPredicate(format: "label == 'Reload'")).allElementsBoundByIndex.first { $0.isHittable }
        XCTAssertNotNil(button, "the menu holds Reload")
        button?.tap()
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        Thread.sleep(forTimeInterval: 1)
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/reload-\(name).png"))
    }

    private func sync(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
        let ack = "\(dir)/ack-\(step)"
        let deadline = Date().addingTimeInterval(90)
        while !FileManager.default.fileExists(atPath: ack) && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ack), "the script acknowledged \(step)")
        Thread.sleep(forTimeInterval: 1)
    }
}
