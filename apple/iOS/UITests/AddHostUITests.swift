import XCTest

/// Home with no host and Add Remote Host against `ios-add-host.sh`'s wheeld. The script passes
/// `WHEEL_ADDRESS`, `WHEEL_CODE` (that wheeld's pairing code) and `WHEEL_SHOTS`.
final class AddHostUITests: XCTestCase {
    @MainActor
    func testAddAHostByAddress() throws {
        let env = ProcessInfo.processInfo.environment
        let address = try XCTUnwrap(env["WHEEL_ADDRESS"], "WHEEL_ADDRESS")
        let code = try XCTUnwrap(env["WHEEL_CODE"], "WHEEL_CODE")
        let shots = try XCTUnwrap(env["WHEEL_SHOTS"], "WHEEL_SHOTS")
        func shot(_ name: String) throws {
            sleep(1)
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(shots)/addhost-\(name).png"))
        }

        let app = XCUIApplication()
        app.launchEnvironment["WHEEL_FORGET_SERVERS"] = "1"
        app.launchEnvironment["WHEEL_NOTIFICATIONS"] = "off"
        app.launch()

        let add = app.buttons["add remote host"]
        XCTAssert(add.waitForExistence(timeout: 20), "home's empty state offers Add Remote Host")
        XCTAssert(app.staticTexts["No Remote Hosts"].exists)
        XCTAssertFalse(app.buttons["home settings"].exists, "the empty home has no bottom bar")
        try shot("1-empty")
        add.tap()

        let field = app.textFields["host field"]
        let hint = app.staticTexts["host hint"]
        XCTAssert(field.waitForExistence(timeout: 10))
        XCTAssertEqual(hint.label, "Type an https:// address")
        try shot("2-address")
        field.tap()
        field.typeText("ssh://me@box\n")
        XCTAssertEqual(hint.label, "Add ssh:// logins on the Mac")
        try shot("3-error")
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 12))
        field.typeText("\(address)\n")
        XCTAssert(app.buttons["scan code"].waitForExistence(timeout: 10), "an https address asks for its code")
        XCTAssert(hint.label.hasPrefix("Paste the pairing code from"), hint.label)
        try shot("4-code")
        field.typeText("\(code)\n")

        XCTAssert(app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'host menu '")).firstMatch.waitForExistence(timeout: 30), "home lists the host")
        XCTAssertFalse(app.buttons["add remote host"].exists)
        try shot("5-home")
        app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'host menu '")).firstMatch.tap()
        XCTAssert(app.buttons["Add Remote Host…"].waitForExistence(timeout: 5))
        app.buttons["Add Remote Host…"].tap()
        XCTAssert(field.waitForExistence(timeout: 10))
        field.tap()
        field.typeText("\(address)\n")
        XCTAssert(hint.label.hasSuffix("already has this address"), hint.label)
        try shot("6-saved")
    }
}
