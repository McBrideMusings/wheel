import XCTest

/// Drives the step list above an agent's composer (wheel-e916.28) with real taps against a wheeld that
/// `.claude/skills/project-verify/tools/ios-steps.sh` set up: an agent at work on step 4 of 6. The test
/// writes `<sync>/step-<name>` after each step and waits for `<sync>/ack-<name>`.
final class StepsUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() { continueAfterFailure = false }

    func testStepsOpenFinishAndLeave() throws {
        let app = XCUIApplication.paired(try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON"))
        app.launch()
        app.openSpace()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }

        let head = app.buttons["steps"]
        XCTAssertTrue(head.waitForExistence(timeout: 60), "the steps show above the composer")
        XCTAssertTrue(head.label.contains("3 of 6 done"), "the first line counts them: \(head.label)")
        let rows = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH 'step '"))
        XCTAssertEqual(rows.count, 2, "folded, only the step in progress and the next show")
        XCTAssertTrue(rows.element(boundBy: 0).label.contains("Draw it on the Mac"), rows.element(boundBy: 0).label)
        sync("folded")

        // A few points over the drawn line, which its touch area reaches.
        rows.element(boundBy: 0).coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 60, dy: -37)).tap()
        let opened = Date().addingTimeInterval(10)
        while rows.count != 6 && Date() < opened { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertEqual(rows.count, 6, "a tap shows every step")
        sync("open")

        // The script finishes the list, which folds to its last step.
        let finished = Date().addingTimeInterval(20)
        while !head.label.contains("6 of 6 done") && Date() < finished { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertTrue(head.label.contains("Run the checks") && head.label.contains("6 of 6 done"), "the last step alone: \(head.label)")
        XCTAssertEqual(rows.count, 0, "a finished list folds")
        sync("done")

        // The script sends the next message.
        XCTAssertTrue(head.waitForNonExistence(timeout: 20), "the finished list goes with the next message")
        sync("gone")

        // The script lists steps again over running tasks, then over subagents that have all finished.
        let tasks = app.descendants(matching: .any)["task rows"]
        for state in ["running", "ended"] {
            let row = app.buttons["task row bash-1"]
            let there = NSPredicate { _, _ in tasks.exists && rows.count == 2 && row.exists == (state == "running") }
            XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: there, object: nil)], timeout: 30), .completed, "steps over \(state) tasks")
            // Between the middles of two 34 pt rows: a row's own frame is its text or its touch area, never its drawn edge.
            let first = state == "running" ? row : app.buttons["subagents"]
            XCTAssertEqual(first.frame.midY - rows.element(boundBy: 1).frame.midY, 38, accuracy: 0.5, "4 points between the boxes over \(state) tasks")
            sync(state)
        }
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
