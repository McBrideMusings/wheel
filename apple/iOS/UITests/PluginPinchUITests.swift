import XCTest

/// Pinches a plugin pane's card with two real fingers against a wheeld that
/// `.claude/skills/project-verify/tools/ios-plugin-pinch.sh` set up: one space whose pane runs a script drawing a card
/// labelled "zoom card" under `scaleEffect` and `magnifyGesture`. The test writes `<sync>/step-<name>` after each step and
/// waits for `<sync>/ack-<name>`; the script reads the script's state from phone.log. Shots go to
/// `<shots>/pinch-<state>.png`.
final class PluginPinchUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() { continueAfterFailure = false }

    func testPinchScalesTheCard() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        app = .paired(pair)
        app.launch()
        allowNotifications()
        app.openSpace()
        let card = app.descendants(matching: .any)["zoom card"]
        XCTAssertTrue(card.waitForExistence(timeout: 40), "the plugin pane draws the card")
        let before = card.frame
        shot("before")
        sync("shown")

        card.pinch(withScale: 0.5, velocity: -1)
        // The script's zoom is read from phone.log by the script; the card's frame is written for it to report, since
        // whether an accessibility frame follows a scaleEffect is SwiftUI's to decide.
        _ = waitFor { card.frame.width < before.width * 0.9 }
        if let dir = env["WHEEL_SYNC_DIR"] {
            try? "before \(before.width)x\(before.height) after \(card.frame.width)x\(card.frame.height)\n"
                .write(toFile: "\(dir)/frames", atomically: true, encoding: .utf8)
        }
        shot("after")
        sync("pinched")
    }

    private func waitFor(_ condition: @escaping () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(10)
        while Date() < deadline {
            if condition() { return true }
            Thread.sleep(forTimeInterval: 0.25)
        }
        return condition()
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        Thread.sleep(forTimeInterval: 1.0)
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/pinch-\(name).png"))
    }

    private func sync(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
        let ack = "\(dir)/ack-\(step)"
        let deadline = Date().addingTimeInterval(60)
        while !FileManager.default.fileExists(atPath: ack) && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ack), "the script acknowledged \(step)")
    }

    /// The system asks to send notifications on the first launch; its alert sits over the app until answered.
    private func allowNotifications() {
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }
    }
}
