import XCTest

/// Drives voice mode with real taps: the keyboard closes, the chat stays, the composer shows the words as they
/// are heard, and X gives the composer back. A clip stands in for the microphone.
/// `.claude/skills/project-verify/tools/ios-voice.sh` sets up wheeld and the clip.
@MainActor
final class VoiceComposerUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() {
        continueAfterFailure = false
    }

    func testComposerVoice() throws {
        let app = XCUIApplication.paired(env["WHEEL_PAIR_JSON"] ?? "")
        app.launchEnvironment["WHEEL_VOICE_FILE"] = env["WHEEL_VOICE_FILE"]
        app.launchEnvironment["WHEEL_VOICE_SILENT"] = "1"
        app.launchEnvironment["WHEEL_DICTATION_MODELS"] = env["WHEEL_DICTATION_MODELS"]
        app.launch()
        app.openSpace()
        let start = app.buttons["voice mode"], end = app.buttons["voice end"]
        XCTAssertTrue(start.waitForExistence(timeout: 30), "the composer offers voice mode")
        // With the keyboard up, as when the person was typing.
        app.textViews.firstMatch.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 10))
        start.tap()
        // The first run asks before it downloads the models.
        let download = app.alerts.buttons["Download"]
        if download.waitForExistence(timeout: 5) { download.tap() }
        XCTAssertTrue(end.waitForExistence(timeout: 10), "the composer shows voice mode")
        XCTAssertTrue(app.keyboards.firstMatch.waitForNonExistence(timeout: 10), "voice mode closes the keyboard")
        XCTAssertTrue(app.buttons["panes button"].isHittable, "the pane's header stays in reach")

        // A download takes minutes.
        let words = app.descendants(matching: .any).matching(identifier: "dictation words").firstMatch
        let deadline = Date().addingTimeInterval(900)
        while !words.exists, Date() < deadline {
            _ = words.waitForExistence(timeout: 2)
        }
        XCTAssertTrue(words.exists, "the words show while they are spoken")
        shot("hearing")
        XCTAssertTrue(words.waitForNonExistence(timeout: 60), "the turn is sent")
        shot("sent")
        app.buttons["voice mute"].tap()
        XCTAssertTrue(app.buttons["Unmute"].waitForExistence(timeout: 5) || app.buttons["voice mute"].label == "Unmute", "the button offers Unmute")
        Thread.sleep(forTimeInterval: 1.5)
        shot("muted")
        end.tap()
        XCTAssertTrue(start.waitForExistence(timeout: 10), "X gives the composer back")
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/voice-\(name).png"))
    }
}
