import XCTest

/// Pasting into the phone's composer (ios-paste.sh): a picture by the edit menu, one by ⌘V, then plain text, then send.
final class PasteUITests: XCTestCase {
    @MainActor
    func testPastedPicturesAttach() throws {
        let env = ProcessInfo.processInfo.environment
        let app = XCUIApplication.paired(try XCTUnwrap(env["WHEEL_PAIR_JSON"]))
        app.launch()
        app.openSpace("proj")
        let field = app.textViews["composer text"]
        XCTAssertTrue(field.waitForExistence(timeout: 30))
        let chips = app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH 'Pasted-'"))
        let removes = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Remove Pasted-'"))

        UIPasteboard.general.image = picture(.systemTeal)
        field.tap()
        field.press(forDuration: 1.2)
        let paste = app.menuItems["Paste"]
        XCTAssertTrue(paste.waitForExistence(timeout: 10), "the edit menu offers Paste for a picture")
        paste.tap()
        XCTAssertTrue(chips.firstMatch.waitForExistence(timeout: 20), "the pasted picture is a chip")
        XCTAssertEqual(removes.count, 1)

        UIPasteboard.general.image = picture(.systemOrange)
        field.typeKey("v", modifierFlags: .command)
        XCTAssertTrue(removes.element(boundBy: 1).waitForExistence(timeout: 20), "⌘V attaches a second picture")

        // A picture and words copied together: both arrive.
        UIPasteboard.general.items = [["public.png": picture(.systemPink).pngData()!, "public.utf8-plain-text": "and this"]]
        field.typeKey("v", modifierFlags: .command)
        XCTAssertTrue(removes.element(boundBy: 2).waitForExistence(timeout: 20), "a mixed paste attaches its picture")
        XCTAssertTrue(NSPredicate(format: "value == 'and this'").wait(for: field), "and keeps its words")
        field.typeKey("a", modifierFlags: .command)
        field.typeText(XCUIKeyboardKey.delete.rawValue)

        UIPasteboard.general.string = "look at these"
        field.typeKey("v", modifierFlags: .command)
        XCTAssertTrue(NSPredicate(format: "value == 'look at these'").wait(for: field), "text still pastes as text")
        try meet("pasted")

        app.buttons["composer send"].tap()
        try meet("sent")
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
