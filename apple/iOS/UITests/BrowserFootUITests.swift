import XCTest

/// Holds a browser pane on screen while `.claude/skills/project-verify/tools/ios-browser-foot.sh` reads what its page is
/// told about the home indicator, and measures what the page drew there.
@MainActor
final class BrowserFootUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() {
        continueAfterFailure = false
    }

    func testPageAtTheHomeIndicator() throws {
        let app = XCUIApplication.paired(try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON"))
        app.launchEnvironment["WHEEL_NOTIFICATIONS"] = "off"
        app.launch()
        app.openSpace()
        if env["WHEEL_ORIENTATION"] == "landscape" { XCUIDevice.shared.orientation = .landscapeLeft }
        addTeardownBlock { @MainActor in XCUIDevice.shared.orientation = .portrait }

        // `viewport-fit=cover`: the row in the pinned bar stands on the inset.
        let row = app.webViews.staticTexts["ROW"]
        XCTAssertTrue(row.waitForExistence(timeout: 30), "the page shows")
        try measure(app, row, "cover-shown")
        try measure(app, row, "cover-tucked")

        app.webViews.textFields.firstMatch.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 10), "the page's field raises the keyboard")
        try measure(app, row, "cover-keyboard")
        XCTAssertTrue(app.keyboards.firstMatch.waitForNonExistence(timeout: 10), "the script closed the keyboard")

        // The panel's address field.
        app.paneMenu.tap()
        let address = app.textFields["browser-address"]
        XCTAssertTrue(address.waitForExistence(timeout: 5), "the panel shows the address")
        address.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 10), "the address field raises the keyboard")
        try measure(app, row, "address")
        address.typeText("\n")
        XCTAssertTrue(app.keyboards.firstMatch.waitForNonExistence(timeout: 10), "Return closes the address field's keyboard")

        // No `viewport-fit`: the script scrolls the page to its end.
        sync("auto")
        let last = app.webViews.staticTexts["LAST"]
        XCTAssertTrue(last.waitForExistence(timeout: 20), "the second page shows")
        try measure(app, app.webViews.textFields.firstMatch, "auto-top")
        try measure(app, last, "auto-shown")
        try measure(app, last, "auto-tucked")
    }

    /// The script puts the page in the state `name`, then the element's foot and the screen's are written down and the
    /// screen is pictured.
    private func measure(_ app: XCUIApplication, _ element: XCUIElement, _ name: String) throws {
        sync("\(name)-set")
        Thread.sleep(forTimeInterval: 1)
        if let dir = env["WHEEL_SHOTS"] {
            try "\(element.frame.maxY) \(app.frame.maxY)\n".write(toFile: "\(dir)/foot-\(name).txt", atomically: true, encoding: .utf8)
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/foot-\(name).png"))
        }
        sync(name)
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
