import XCTest

/// Pasting into the phone's composer (ios-paste.sh): a picture by the edit menu, one by ⌘V, then plain text, then send;
/// and, in a launch of its own, ⌘V straight after the edit menu's Paste.
final class PasteUITests: XCTestCase {
    @MainActor
    func testPastedPicturesAttach() throws {
        let env = ProcessInfo.processInfo.environment
        let app = XCUIApplication.paired(try XCTUnwrap(env["WHEEL_PAIR_JSON"]))
        app.launchEnvironment["WHEEL_TEST_HOOKS"] = "1"
        app.launch()
        app.openSpace("proj")
        let field = app.textViews["composer text"]
        XCTAssertTrue(field.waitForExistence(timeout: 30))
        let chips = app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH 'Pasted-'"))
        let removes = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Remove Pasted-'"))

        field.tap()
        attachHardwareKeyboard(field)

        appCopies("picture")
        commandV(field)
        XCTAssertTrue(chips.firstMatch.waitForExistence(timeout: 20), "⌘V attaches the picture as a chip")
        XCTAssertEqual(removes.count, 1)

        // A picture and words copied together: both arrive.
        appCopies("mixed")
        commandV(field)
        XCTAssertTrue(removes.element(boundBy: 1).waitForExistence(timeout: 20), "a mixed paste attaches its picture")
        XCTAssertTrue(NSPredicate(format: "value == 'and this'").wait(for: field), "and keeps its words")
        field.typeKey("a", modifierFlags: .command)
        field.typeText(XCUIKeyboardKey.delete.rawValue)

        appCopies("text")
        commandV(field)
        XCTAssertTrue(NSPredicate(format: "value == 'look at these'").wait(for: field), "text still pastes as text")

        // Another app's picture, by the edit menu. It comes last: the paste banner it raises holds the keyboard.
        UIPasteboard.general.image = picture(.systemTeal)
        field.press(forDuration: 1.2)
        let paste = app.menuItems["Paste"]
        XCTAssertTrue(paste.waitForExistence(timeout: 10), "the edit menu offers Paste for a picture")
        paste.tap()
        XCTAssertTrue(removes.element(boundBy: 2).waitForExistence(timeout: 20), "the menu's Paste attaches a third picture")
        try meet("pasted")

        app.buttons["composer send"].tap()
        try meet("sent")
    }

    /// The key goes straight after the menu's Paste, while the edit menu may still be open.
    @MainActor
    func testCommandVStraightAfterMenuPaste() throws {
        let env = ProcessInfo.processInfo.environment
        let app = XCUIApplication.paired(try XCTUnwrap(env["WHEEL_PAIR_JSON"]))
        app.launchEnvironment["WHEEL_TEST_HOOKS"] = "1"
        app.launch()
        app.openSpace("proj")
        let field = app.textViews["composer text"]
        XCTAssertTrue(field.waitForExistence(timeout: 30))
        let removes = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Remove Pasted-'"))

        field.tap()
        attachHardwareKeyboard(field)
        appCopies("picture")
        field.press(forDuration: 1.2)
        let paste = app.menuItems["Paste"]
        XCTAssertTrue(paste.waitForExistence(timeout: 10), "the edit menu offers Paste for a picture")
        paste.tap()
        XCTAssertTrue(removes.firstMatch.waitForExistence(timeout: 20), "the pasted picture is a chip")

        commandV(field)
        XCTAssertTrue(removes.element(boundBy: 1).waitForExistence(timeout: 20), "⌘V straight after the menu attaches")
        try meet("straight")
    }

    /// The simulator spends a launch's first hardware key attaching the keyboard, so an arrow goes before any ⌘V.
    @MainActor
    private func attachHardwareKeyboard(_ field: XCUIElement) {
        field.typeKey(.rightArrow, modifierFlags: [])
    }

    /// The app puts `content` on the pasteboard itself (`TestPasteboard`), so pasting it raises no banner before the
    /// next ⌘V.
    @MainActor
    private func appCopies(_ content: String) {
        let set = XCTDarwinNotificationExpectation(notificationName: "wheel.debug.pasteboard.set")
        CFNotificationCenterPostNotification(CFNotificationCenterGetDarwinNotifyCenter(),
                                             CFNotificationName("wheel.debug.pasteboard.\(content)" as CFString), nil, nil, true)
        XCTAssertEqual(XCTWaiter().wait(for: [set], timeout: 20), .completed, "the app copied \(content)")
    }

    /// ⌘V, with the app asked to log what holds the keyboard as the key is sent.
    @MainActor
    private func commandV(_ field: XCUIElement) {
        CFNotificationCenterPostNotification(CFNotificationCenterGetDarwinNotifyCenter(),
                                             CFNotificationName("wheel.debug.first-responder" as CFString), nil, nil, true)
        field.typeKey("v", modifierFlags: .command)
    }

    private func picture(_ color: UIColor) -> UIImage {
        UIGraphicsImageRenderer(size: CGSize(width: 300, height: 200)).image { context in
            color.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 300, height: 200))
        }
    }

    /// Tells the script this point is reached and waits for it to say go on.
    private func meet(_ name: String) throws {
        let dir = try XCTUnwrap(ProcessInfo.processInfo.environment["WHEEL_SYNC_DIR"])
        FileManager.default.createFile(atPath: "\(dir)/step-\(name)", contents: nil)
        let ack = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in FileManager.default.fileExists(atPath: "\(dir)/ack-\(name)") }, object: nil)
        XCTAssertEqual(XCTWaiter().wait(for: [ack], timeout: 120), .completed, "the script acked \(name)")
    }
}

private extension NSPredicate {
    func wait(for element: XCUIElement) -> Bool {
        XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: self, object: element)], timeout: 20) == .completed
    }
}
