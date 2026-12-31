import XCTest

/// Drives the composer's dictation with real taps: the waveform row and the words as they are heard,
/// Cancel keeping the draft, and Stop putting the text in it. A clip stands in for the microphone.
/// `.claude/skills/project-verify/tools/ios-dictation.sh` sets up wheeld and the clip.
@MainActor
final class DictationLiveUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() {
        continueAfterFailure = false
    }

    func testLiveWords() throws {
        let app = XCUIApplication.paired(env["WHEEL_PAIR_JSON"] ?? "")
        app.launchEnvironment["WHEEL_DICTATION_FILE"] = env["WHEEL_DICTATION_FILE"]
        app.launchEnvironment["WHEEL_DICTATION_MODELS"] = env["WHEEL_DICTATION_MODELS"]
        app.launch()
        app.openSpace()
        let mic = app.buttons["dictate"], cancel = app.buttons["Cancel dictation"]
        XCTAssertTrue(mic.waitForExistence(timeout: 30), "the composer holds the mic")

        // The first run downloads the models, which takes minutes.
        let deadline = Date().addingTimeInterval(900)
        while !cancel.exists, Date() < deadline {
            let download = app.alerts.buttons["Download"]
            if download.exists { download.tap() } else if mic.exists { mic.tap() }
            _ = cancel.waitForExistence(timeout: 5)
        }
        XCTAssertTrue(cancel.exists, "recording shows the waveform row")
        let words = app.descendants(matching: .any).matching(identifier: "dictation words").firstMatch
        XCTAssertTrue(words.waitForExistence(timeout: 5))
        shot("started")
        Thread.sleep(forTimeInterval: 5)
        shot("hearing")
        Thread.sleep(forTimeInterval: 8)
        shot("settled")
        cancel.tap()
        XCTAssertTrue(waitGone(cancel), "Cancel ends the recording")
        XCTAssertFalse(app.textViews.firstMatch.value.map { "\($0)".lowercased().contains("build") } ?? false, "Cancel keeps the words out of the draft")

        mic.tap()
        XCTAssertTrue(cancel.waitForExistence(timeout: 10))
        Thread.sleep(forTimeInterval: 8)
        mic.tap()
        let field = app.textViews.firstMatch
        let has = expectation(for: NSPredicate(format: "value CONTAINS[c] 'release page'"), evaluatedWith: field)
        wait(for: [has], timeout: 60)
        XCTAssertTrue("\(field.value ?? "")".lowercased().contains("build"), "the whole clip is in the draft: \(field.value ?? "")")
        print("draft: \(field.value ?? "")")
        Thread.sleep(forTimeInterval: 2)
        shot("stopped")
    }

    private func waitGone(_ element: XCUIElement) -> Bool {
        element.waitForNonExistence(timeout: 10)
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/dictation-\(name).png"))
    }
}
