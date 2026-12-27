import XCTest

/// Drives Settings › Speech and voice's Voice row with real taps: the speaker and the voice menu are apart,
/// the speaker is a 44 pt target and the row is as tall as a plain one.
/// `.claude/skills/project-verify/tools/ios-speech-voice.sh` sets up wheeld and waits at each step.
@MainActor
final class SpeechVoiceUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() {
        continueAfterFailure = false
    }

    func testVoiceRow() throws {
        let app = XCUIApplication.paired(env["WHEEL_PAIR_JSON"] ?? "")
        app.launchEnvironment["WHEEL_SETTINGS"] = "1"
        app.launch()
        let page = app.buttons["settings speech"]
        XCTAssertTrue(page.waitForExistence(timeout: 40), "the gear lists Speech and voice")
        page.tap()
        let speaker = app.buttons["speech-hear-voice"]
        let menu = app.buttons["speech-voice"]
        XCTAssertTrue(speaker.waitForExistence(timeout: 10), "Speech and voice shows the Voice row")
        XCTAssertTrue(menu.waitForExistence(timeout: 10))
        let model = app.buttons["speech-choice"]
        XCTAssertTrue(model.waitForExistence(timeout: 10))

        // The longest name the menu holds, so the row is pictured at its tightest.
        menu.tap()
        // The closed picker's own label holds a voice name too, so it is left out.
        let names = app.buttons.matching(NSPredicate(format: "identifier != 'speech-voice' AND (label CONTAINS '(Compact' OR label CONTAINS '(Enhanced' OR label CONTAINS '(Premium')"))
        XCTAssertTrue(names.firstMatch.waitForExistence(timeout: 5), "the voice menu opens")
        let longest = names.allElementsBoundByIndex.filter(\.isHittable).max { $0.label.count < $1.label.count }
        longest?.tap()
        XCTAssertTrue(speaker.waitForExistence(timeout: 5))
        shot("row")

        let row = { (control: XCUIElement) in app.cells.containing(.button, identifier: control.identifier).firstMatch.frame }
        print("frames: speaker \(speaker.frame) menu \(menu.frame) voice row \(row(menu)) model row \(row(model))")
        XCTAssertGreaterThanOrEqual(speaker.frame.width, 44)
        XCTAssertGreaterThanOrEqual(speaker.frame.height, 44)
        XCTAssertGreaterThanOrEqual(speaker.frame.minX - menu.frame.maxX, 8, "a clear gap between the menu and the speaker")
        XCTAssertEqual(row(menu).height, row(model).height, accuracy: 1)

        // The speaker's edge nearest the menu speaks and opens no menu.
        speaker.coordinate(withNormalizedOffset: CGVector(dx: 0.05, dy: 0.5)).tap()
        sync("heard")
        XCTAssertFalse(names.firstMatch.exists, "the speaker opens no menu")

        // The menu's edge nearest the speaker opens the menu and speaks nothing.
        menu.coordinate(withNormalizedOffset: CGVector(dx: 0.97, dy: 0.5)).tap()
        XCTAssertTrue(names.firstMatch.waitForExistence(timeout: 5), "the menu's arrows open the menu")
        shot("menu")
        sync("menu")
    }

    private func sync(_ name: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(name)", contents: nil)
        let deadline = Date().addingTimeInterval(30)
        while !FileManager.default.fileExists(atPath: "\(dir)/ack-\(name)"), Date() < deadline {
            Thread.sleep(forTimeInterval: 0.25)
        }
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        Thread.sleep(forTimeInterval: 1)
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/speech-voice-\(name).png"))
    }
}
