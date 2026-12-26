import UIKit
import XCTest

/// Types, pastes and presses hardware keys in the agent chat's message box, against a wheeld
/// `.claude/skills/project-verify/tools/ios-composer-link.sh` set up: one space holding the fake agent's pane.
/// At each step the test writes `<sync>/step-<name>` and waits for the script's `<sync>/ack-<name>`.
@MainActor
final class ComposerLinkUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    func testTypingPasteAndKeys() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        app = .paired(pair)
        app.launch()
        allowNotifications()

        // What a hardware delete does in home's search field, the control for the message box.
        XCTAssertTrue(app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'space '")).firstMatch.waitForExistence(timeout: 40), "home lists the space")
        app.buttons["home search"].tap()
        let search = app.textFields["home search field"]
        XCTAssertTrue(search.waitForExistence(timeout: 10), "home has its search field")
        search.tap()
        search.typeText("seex")
        search.typeKey(.delete, modifierFlags: [])
        sleep(1)
        let control = search.value as? String ?? ""
        print("hardware delete in home's search field left: \(control)")
        app.buttons["home search"].tap()
        app.openSpace()

        let field = app.textViews["composer text"]
        XCTAssertTrue(field.waitForExistence(timeout: 20), "the chat has its message box")
        field.tap()

        // Typing, the on-screen delete key and a hardware one.
        field.typeText("seexx")
        field.typeText(XCUIKeyboardKey.delete.rawValue)
        XCTAssertEqual(field.value as? String, "seex", "the on-screen delete took one letter")
        field.typeKey(.delete, modifierFlags: [])
        sleep(1)
        let left = field.value as? String ?? ""
        XCTAssertEqual(left, control == "see" ? "see" : "seex", "the hardware delete does what it does in home's search field (\(control))")
        if left == "seex" { field.typeText(XCUIKeyboardKey.delete.rawValue) }
        field.typeText(" ")

        // A pasted link draws as a chip, so the address is no longer in the box's text.
        UIPasteboard.general.string = "https://example.com/a/page"
        field.typeKey("v", modifierFlags: .command)
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow Paste"]
        if allow.waitForExistence(timeout: 3) { allow.tap() }
        field.typeText(" now")
        sleep(3)
        let shown = field.value as? String ?? ""
        XCTAssertFalse(shown.contains("https"), "the pasted link draws as a chip: \(shown)")
        XCTAssertTrue(shown.hasPrefix("see ") && shown.hasSuffix(" now"), "the words around the chip stay: \(shown)")
        shot("pasted")

        // The on-screen Return is a new line and sends nothing; the Send button sends. The simulator delivers no
        // hardware Return (or delete, above), so a keyboard's Shift-, Command- and plain Return are not driven here.
        field.typeText("\nmore")
        XCTAssertTrue((field.value as? String ?? "").contains("\nmore"), "Return made a new line, the box holds \(String(describing: field.value))")
        app.buttons["composer send"].tap()
        step("sent")
        XCTAssertEqual(field.value as? String ?? "", "", "Send sent and emptied the box")
        shot("sent")

        // A link typed by hand stays as text.
        field.tap()
        field.typeText("https://example.com/typed")
        XCTAssertEqual(field.value as? String, "https://example.com/typed", "a typed link is not a chip")
        app.buttons["composer send"].tap()
        step("typed")
        shot("typed")
    }

    private func step(_ name: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(name)", contents: nil)
        for _ in 0 ..< 240 where !FileManager.default.fileExists(atPath: "\(dir)/ack-\(name)") { usleep(250_000) }
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/composer-link-\(name).png"))
    }

    private func allowNotifications() {
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow"]
        if allow.waitForExistence(timeout: 5) { allow.tap() }
    }
}
