import XCTest

/// Saves and uses a chat preset from the machine's Appearance page against a wheeld that
/// `.claude/skills/project-verify/tools/ios-presets.sh` set up. The test writes `<sync>/step-<name>`
/// after each step and waits for `ack-<name>`.
final class PresetsUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() { continueAfterFailure = false }

    func testSaveAndUseAChatPreset() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let app = XCUIApplication.paired(pair)
        app.launchEnvironment["WHEEL_SETTINGS"] = "1"
        app.launch()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }

        let machine = app.buttons["machine presetcheck"]
        if !machine.waitForExistence(timeout: 120) { dump(app) }
        XCTAssertTrue(machine.exists, "Settings lists the machine")
        machine.tap()

        let appearance = app.buttons["Appearance"]
        if !appearance.waitForExistence(timeout: 60) { dump(app) }
        XCTAssertTrue(appearance.exists, "the machine page lists Appearance")
        appearance.tap()

        let name = app.textFields["preset-name-chat"]
        let interface = app.buttons["appearance-interface-size"]
        for _ in 0..<8 where !name.isHittable { app.swipeUp() }
        if !name.isHittable { dump(app) }
        XCTAssertTrue(name.isHittable, "the chat preset name field shows")
        name.tap()
        name.typeText("Reading\n")
        let preset = app.buttons["preset-chat-Reading"]
        XCTAssertTrue(preset.waitForExistence(timeout: 20), "the saved preset is listed")
        sync("saved")
        XCTAssertTrue(wait(preset, selected: false), "another value unmarks it")
        sync("unmarked")
        preset.tap()
        XCTAssertTrue(wait(preset, selected: true), "using it marks it")
        sync("used")

        for _ in 0..<8 where !interface.isHittable { app.swipeUp() }
        if !interface.isHittable { dump(app) }
        XCTAssertTrue(interface.isHittable, "the interface size shows")
        sync("interface")
        sync("interface-large")

        // The sample of every element sits under the chat presets.
        let sample = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "A sample reply")).firstMatch
        for _ in 0..<12 where !sample.isHittable { app.swipeDown() }
        if !sample.isHittable { dump(app) }
        XCTAssertTrue(sample.isHittable, "the chat sample shows")
        sync("sample")
        app.swipeUp()
        sync("sample-more")
        app.swipeUp()
        sync("sample-end")
    }

    /// A pane set to `settings` draws the settings as its page.
    func testSettingsPane() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let app = XCUIApplication.paired(pair)
        app.launch()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }

        let space = app.staticTexts.matching(NSPredicate(format: "label == %@", "panework")).firstMatch
        if !space.waitForExistence(timeout: 120) { dump(app) }
        XCTAssertTrue(space.exists, "home lists the space")
        space.tap()
        let row = app.buttons["picker row settings"]
        if !row.waitForExistence(timeout: 30) { dump(app) }
        XCTAssertTrue(row.exists, "the empty pane lists Settings")
        sync("picker")
        row.tap()
        let speech = app.buttons["settings speech"]
        if !speech.waitForExistence(timeout: 30) { dump(app) }
        XCTAssertTrue(speech.exists, "the pane draws the settings")
        XCTAssertFalse(app.buttons["Done"].exists, "a pane has nothing to dismiss")
        sync("pane")
    }

    private func wait(_ element: XCUIElement, selected: Bool) -> Bool {
        let want = NSPredicate(format: "isSelected == %d", selected)
        return XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: want, object: element)], timeout: 20) == .completed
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
