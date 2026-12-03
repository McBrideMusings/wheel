import XCTest

/// Drives the tool-call sheet (wheel-grl9.2.11) with real taps against a wheeld that
/// `.claude/skills/project-verify/tools/ios-tool-sheet.sh` set up: a fake agent running "tool sheet"
/// (a described command that succeeded, one that failed with exit code 2, and one still running).
/// The test writes `<sync>/step-<name>` after each step and waits for `<sync>/ack-<name>`.
final class ToolSheetUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() { continueAfterFailure = false }

    func testRunningSucceededFailedAndRerun() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let folder = try XCTUnwrap(env["WHEEL_TOOL_FOLDER"], "WHEEL_TOOL_FOLDER")
        let app = XCUIApplication.paired(pair)
        app.launch()
        app.openSpace()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }

        // The turn's calls are one line; it opens onto each call's own line.
        let live = app.buttons["tool call sheet-live"]
        // While the turn runs its line reads "Running 3 commands" (after, "Worked for …") and opens onto
        // the run of calls ("Ran commands 3"), which opens onto each call's own line.
        let turn = app.buttons.matching(NSPredicate(format: "label MATCHES %@", "(?s)^(Work|Running ).*")).firstMatch
        let run = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Ran ")).firstMatch
        _ = turn.waitForExistence(timeout: 180) || live.exists
        if !live.exists && !run.exists { turn.tap() }
        if !live.waitForExistence(timeout: 3) && run.waitForExistence(timeout: 5) { run.tap() }
        _ = live.waitForExistence(timeout: 10)
        if !live.exists, let dir = env["WHEEL_SYNC_DIR"] {
            try? app.debugDescription.write(toFile: "\(dir)/tree.txt", atomically: true, encoding: .utf8)
        }
        XCTAssertTrue(live.exists, "the running call has its own line")

        // Case 1: a live call's output reads "Running…".
        live.tap()
        let badge = app.staticTexts["tool badge"]
        XCTAssertTrue(badge.waitForExistence(timeout: 10), "the sheet opens with its badge")
        XCTAssertEqual(badge.label, "Running")
        XCTAssertEqual(app.staticTexts["tool output"].label, "Running…")
        XCTAssertEqual(app.staticTexts["tool description"].label, "Wait half an hour")
        XCTAssertEqual(app.staticTexts["tool input"].label, "sleep 1800")
        let meta = app.staticTexts["tool meta"]
        XCTAssertTrue(meta.label.hasSuffix(folder), "the meta line ends with the folder: \(meta.label)")
        XCTAssertFalse(meta.label.contains("exit"), "a running call has no exit code: \(meta.label)")
        XCTAssertEqual(app.staticTexts["Command"].exists, true)
        sync("running")
        close(app)
        XCTAssertTrue(badge.waitForNonExistence(timeout: 10), "✕ closes the sheet")

        // The failed command: its badge and exit code.
        app.buttons["tool call sheet-fail"].tap()
        XCTAssertTrue(badge.waitForExistence(timeout: 10))
        XCTAssertEqual(badge.label, "Failed")
        XCTAssertTrue(meta.label.hasPrefix("exit 2 · ") || meta.label.contains(" · exit 2 · "), "the meta line reads exit 2: \(meta.label)")
        XCTAssertTrue(app.staticTexts["tool output"].label.contains("No such file or directory"), app.staticTexts["tool output"].label)
        XCTAssertFalse(app.staticTexts["tool description"].exists, "a call titled by its command has no description")
        sync("failed")
        close(app)
        XCTAssertTrue(badge.waitForNonExistence(timeout: 10))

        // The described command that succeeded: badge, exit 0, output, and copy.
        app.buttons["tool call sheet-ok"].tap()
        XCTAssertTrue(badge.waitForExistence(timeout: 10))
        XCTAssertEqual(badge.label, "Completed")
        XCTAssertTrue(meta.label.contains("exit 0"), "the meta line reads exit 0: \(meta.label)")
        XCTAssertEqual(app.staticTexts["tool output"].label, "alpha\nbeta\ngamma")
        app.buttons["copy tool output"].tap()
        app.buttons["copy tool input"].tap()
        sync("succeeded")

        // Case 2: Rerun opens a terminal pane running the command in the call's folder, and closes the sheet.
        let rerun = app.buttons["tool rerun"]
        XCTAssertTrue(rerun.exists, "a command offers Rerun")
        XCTAssertGreaterThanOrEqual(rerun.frame.height, 44, "Rerun is a full-height capsule: \(rerun.frame)")
        rerun.tap()
        XCTAssertTrue(badge.waitForNonExistence(timeout: 10), "Rerun closes the sheet")
        sync("rerun")
    }

    /// Close the sheet with its ✕; when it is not found, leave the accessibility tree for the script.
    private func close(_ app: XCUIApplication) {
        let button = app.buttons["sheet close"]
        if !button.waitForExistence(timeout: 10), let dir = env["WHEEL_SYNC_DIR"] {
            try? app.debugDescription.write(toFile: "\(dir)/tree.txt", atomically: true, encoding: .utf8)
        }
        button.tap()
    }

    private func sync(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
        let ack = "\(dir)/ack-\(step)"
        let deadline = Date().addingTimeInterval(600)
        while !FileManager.default.fileExists(atPath: ack) && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ack), "the script acknowledged \(step)")
    }
}
