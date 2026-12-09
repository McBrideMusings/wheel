import XCTest

/// Raises the keyboard from a field on a browser pane's page, against the wheeld that
/// `.claude/skills/project-verify/tools/ios-browser-keyboard.sh` set up. The script reads the page's
/// visible height at the `keyboard` step and compares it with the room above the keyboard.
@MainActor
final class BrowserKeyboardUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() {
        continueAfterFailure = false
    }

    func testPageFillsTheRoomAboveTheKeyboard() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let app = XCUIApplication.paired(pair)
        app.launchEnvironment["WHEEL_NOTIFICATIONS"] = "off"
        app.launch()
        app.openSpace()
        let field = app.webViews.textFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 30), "the page's field shows")
        sync("loaded")
        field.tap()
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(keyboard.waitForExistence(timeout: 10), "the keyboard rises")
        Thread.sleep(forTimeInterval: 2)
        let web = app.webViews.firstMatch.frame
        let frames = "web \(web.minY) \(web.maxY)\nkeyboard \(keyboard.frame.minY) \(keyboard.frame.maxY)\nscreen \(app.frame.maxY)\n"
        if let dir = env["WHEEL_SHOTS"] {
            try frames.write(toFile: "\(dir)/keyboard-frames.txt", atomically: true, encoding: .utf8)
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/keyboard-up.png"))
        }
        sync("keyboard")

        // The toolbar's own address field: its keyboard lifts the toolbar to rest on the keyboard, once, and the page
        // keeps the room above the toolbar.
        XCTAssertTrue(waitGone(keyboard), "the script closed the page field's keyboard")
        let address = app.textFields["browser-address"]
        address.tap()
        XCTAssertTrue(keyboard.waitForExistence(timeout: 10), "the address field raises the keyboard")
        Thread.sleep(forTimeInterval: 2)
        let gap = keyboard.frame.minY - address.frame.maxY
        let room = app.webViews.firstMatch.frame.height
        if let dir = env["WHEEL_SHOTS"] {
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/address-keyboard-up.png"))
        }
        print("address field gap above the keyboard \(gap), web view height \(room)")
        XCTAssertGreaterThanOrEqual(gap, 0, "the toolbar is above the keyboard")
        XCTAssertLessThanOrEqual(gap, 80, "the toolbar rests on the keyboard, gap \(gap)")
        XCTAssertGreaterThan(room, 300, "the page keeps its room, \(room) tall")
    }

    private func waitGone(_ element: XCUIElement) -> Bool {
        let deadline = Date().addingTimeInterval(10)
        while element.exists && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        return !element.exists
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
