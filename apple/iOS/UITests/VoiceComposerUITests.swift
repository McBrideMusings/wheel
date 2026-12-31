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

        // Away from the voiced composer voice floats as a pill, and its orb leads back.
        app.panesOpener.tap()
        Thread.sleep(forTimeInterval: 2)
        shot("panes")
        // The page under the list has a pill of its own, covered: the one on screen is the hittable one.
        let orbs = app.buttons.matching(identifier: "voice pill orb")
        let orb = orbs.firstMatch
        XCTAssertTrue(orb.waitForExistence(timeout: 10), "the panes list shows the voice pill")
        shot("pill")
        app.onScreen(orbs).tap()
        XCTAssertTrue(end.waitForExistence(timeout: 10) && app.buttons["panes button"].firstMatch.exists, "the orb goes back to the voiced pane")
        XCTAssertTrue(orb.waitForNonExistence(timeout: 10), "the voiced pane has no pill")

        // Another agent's composer cannot take the microphone while voice mode has it.
        app.panesOpener.tap()
        let other = app.descendants(matching: .any)["pane row \(env["WHEEL_SECOND_PANE"] ?? "")"].firstMatch
        XCTAssertTrue(other.waitForExistence(timeout: 10), "the panes list has the second agent")
        other.tap()
        XCTAssertTrue(orb.waitForExistence(timeout: 10), "another pane shows the voice pill")
        Thread.sleep(forTimeInterval: 1)
        let dictate = app.onScreen(app.buttons.matching(identifier: "dictate"))
        XCTAssertTrue(dictate.exists && !dictate.isEnabled, "dictation is refused while voice mode is on")
        shot("other-pane")
        app.onScreen(orbs).tap()
        XCTAssertTrue(end.waitForExistence(timeout: 10))
        end.tap()
        XCTAssertTrue(start.waitForExistence(timeout: 10), "X gives the composer back")
    }

    /// A microphone that cannot start ends voice mode and the composer says why, until the next send.
    func testVoiceFailureSaysWhy() throws {
        // The pairing the first test made: a code pairs once.
        let app = XCUIApplication()
        app.launchEnvironment["WHEEL_VOICE_FILE"] = "/nonexistent.wav"
        app.launchEnvironment["WHEEL_VOICE_SILENT"] = "1"
        app.launchEnvironment["WHEEL_DICTATION_MODELS"] = env["WHEEL_DICTATION_MODELS"]
        app.launch()
        app.openSpace()
        let start = app.buttons["voice mode"]
        XCTAssertTrue(start.waitForExistence(timeout: 30))
        let before = Set(app.staticTexts.allElementsBoundByIndex.map(\.label))
        start.tap()
        let download = app.alerts.buttons["Download"]
        if download.waitForExistence(timeout: 5) { download.tap() }
        XCTAssertTrue(app.buttons["voice end"].waitForNonExistence(timeout: 120), "voice mode ends")
        XCTAssertTrue(start.waitForExistence(timeout: 10))
        Thread.sleep(forTimeInterval: 2)
        shot("failed")
        let said = Set(app.staticTexts.allElementsBoundByIndex.map(\.label)).subtracting(before)
        XCTAssertFalse(said.isEmpty, "the composer says why voice mode ended")
        let field = app.textViews.firstMatch
        field.tap()
        field.typeText("carry on")
        app.buttons["Send"].firstMatch.tap()
        Thread.sleep(forTimeInterval: 3)
        shot("failed-sent")
        for why in said { XCTAssertFalse(app.staticTexts[why].exists, "the reason goes with the next send: \(why)") }
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/voice-\(name).png"))
    }
}
