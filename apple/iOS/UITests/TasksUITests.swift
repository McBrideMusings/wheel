import XCTest

/// Drives the background tasks sheet (wheel-grl9.2.10) with real taps against a wheeld that
/// `.claude/skills/project-verify/tools/ios-tasks.sh` set up: a fake agent running "start background"
/// (a command `bash-1` and two subagents). The test writes `<sync>/step-<name>` after each step and
/// waits for `<sync>/ack-<name>`.
final class TasksUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() { continueAfterFailure = false }

    func testStopAndFinished() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let app = XCUIApplication.paired(pair)
        app.launch()
        app.openSpace()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }

        // Three tasks run: the command has a row above the composer, and the two subagents share a line that opens the sheet.
        let open = app.buttons["subagents"]
        XCTAssertTrue(open.waitForExistence(timeout: 60), "the subagents have a line")
        XCTAssertTrue(open.label.contains("0 of 2 done"), "the line counts them: \(open.label)")
        let row = app.buttons["task row bash-1"]
        XCTAssertTrue(row.label.contains("Build the Release app") && row.label.contains("42%"), "the command's row: \(row.label)")
        XCTAssertFalse(app.buttons["task row agent-1"].exists, "a subagent has no row of its own")
        sync("rows")
        row.tap()
        XCTAssertTrue(app.staticTexts["Background tasks"].waitForExistence(timeout: 10), "a row opens the sheet")
        app.buttons["sheet close"].tap()
        XCTAssertTrue(open.waitForExistence(timeout: 10))
        open.tap()
        XCTAssertTrue(app.staticTexts["Background tasks"].waitForExistence(timeout: 10), "the sheet's title draws")

        // Case 1: a running task shows a stop button and a live timer.
        let stop = app.buttons["stop task bash-1"]
        XCTAssertTrue(stop.waitForExistence(timeout: 10), "the running command has a stop button")
        let progress = app.staticTexts["task progress bash-1"]
        XCTAssertTrue(progress.exists)
        let before = progress.label
        Thread.sleep(forTimeInterval: 2.5)
        let after = progress.label
        XCTAssertNotEqual(before, after, "the timer moves: \(before) then \(after)")
        XCTAssertTrue(after.contains("line 3"), "the progress line is the latest output: \(after)")
        // The medium detent draws the sheet inset from the screen's edges, scaled to fit, so sizes are
        // read against the close button, which the sheet lays out at 46pt.
        let scale = app.buttons["sheet close"].frame.width / 46
        XCTAssertGreaterThanOrEqual(stop.frame.width / scale, 44, "the stop button's hit area is at least 44pt: \(stop.frame), scale \(scale)")
        sync("running")

        stop.tap()
        // A finished row is one button whose label holds its texts.
        let ended = app.buttons["finished task bash-1"]
        XCTAssertTrue(ended.waitForExistence(timeout: 20), "the stopped command moves to Finished")
        XCTAssertTrue(ended.label.contains("Stopped"), "it ended stopped: \(ended.label)")
        XCTAssertFalse(app.buttons["stop task bash-1"].exists, "a finished task has no stop button")
        sync("stopped")

        // Case 2: a failed task shows its exit code (the script ends the tasks, the command failing with 2).
        let deadline = Date().addingTimeInterval(20)
        while !ended.label.contains("Failed · exit 2") && Date() < deadline { Thread.sleep(forTimeInterval: 0.25) }
        XCTAssertTrue(ended.label.contains("Failed · exit 2"), "the failed command shows its exit code: \(ended.label)")
        XCTAssertTrue(app.buttons["finished task agent-1"].label.contains("Completed"), app.buttons["finished task agent-1"].label)
        sync("failed")

        ended.tap()
        let detail = app.staticTexts["task detail end"]
        XCTAssertTrue(detail.waitForExistence(timeout: 10), "the chevron opens the task's detail")
        XCTAssertEqual(detail.label, "Failed · exit 2")
        XCTAssertTrue(app.staticTexts["task detail output"].label.contains("line 3"), "the detail shows the last lines")
        sync("detail")

        // The subagents finished since the last message, so their line stays above the composer.
        // The detail's identifier reaches its only button, Back.
        app.buttons["task detail bash-1"].tap()
        app.buttons["sheet close"].tap()
        XCTAssertTrue(open.waitForExistence(timeout: 10), "the finished subagents keep their line")
        XCTAssertTrue(open.label.contains("2 of 2 done"), "the line counts them: \(open.label)")
        XCTAssertFalse(row.exists, "the ended command has no row")
        sync("finished")
    }

    private func sync(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
        let ack = "\(dir)/ack-\(step)"
        let deadline = Date().addingTimeInterval(60)
        while !FileManager.default.fileExists(atPath: ack) && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ack), "the script acknowledged \(step)")
    }
}
