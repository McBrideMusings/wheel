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
        app.openSpace()

        let field = app.textViews["composer text"]
        XCTAssertTrue(field.waitForExistence(timeout: 20), "the chat has its message box")
        field.tap()

        // Typing, and the delete key.
        field.typeText("seex")
        field.typeKey(.delete, modifierFlags: [])
        field.typeText(" ")
        XCTAssertEqual(field.value as? String, "see ", "typed text is in the box, and delete took one letter")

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

        // Shift-Return is a new line and sends nothing; Command-Return sends.
        field.typeKey(.return, modifierFlags: .shift)
        field.typeText("more")
        XCTAssertTrue((field.value as? String ?? "").contains("\nmore"), "Shift-Return made a new line")
        field.typeKey(.return, modifierFlags: .command)
        step("sent")
        XCTAssertEqual(field.value as? String ?? "", "", "Command-Return sent and emptied the box")
        shot("sent")

        // A link typed by hand stays as text, and Return alone sends.
        field.tap()
        field.typeText("https://example.com/typed")
        XCTAssertEqual(field.value as? String, "https://example.com/typed", "a typed link is not a chip")
        field.typeKey(.return, modifierFlags: [])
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
