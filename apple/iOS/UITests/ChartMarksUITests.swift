import XCTest

/// Reads every chart of `.claude/skills/project-verify/tools/ios-chart.sh` by its accessibility labels.
/// The script sends one chart after each step the test writes to `<sync>/step-<name>`.
final class ChartMarksUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() { continueAfterFailure = false }

    func testEveryMarkIsDrawnAndSpoken() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let names = try XCTUnwrap(env["WHEEL_CHARTS"], "WHEEL_CHARTS").split(separator: ",").map(String.init)
        let app = XCUIApplication.paired(pair)
        app.launch()
        app.openSpace()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }

        sync("ready")
        for name in names {
            let drawn = name != "undrawn"
            let format = drawn ? "label == %@" : "label CONTAINS %@"
            let wanted = drawn ? "chart \(name)" : "mark \"geoshape\" is not drawn"
            let chart = app.descendants(matching: .any).matching(NSPredicate(format: format, wanted)).firstMatch
            if !chart.waitForExistence(timeout: 60) { dump(app) }
            XCTAssertTrue(chart.exists, "\(name) is on screen")
            if name == "stacked" {
                let bar = app.descendants(matching: .any)["green, Mon: 3"].firstMatch
                XCTAssertTrue(bar.exists, "a bar speaks its series, day and value")
                // Three days across the card: a narrower bar means the chart did not fill its width.
                XCTAssertGreaterThan(bar.frame.width, 40, "the chart fills the card")
            } else if drawn && name != "text" {
                XCTAssertGreaterThan(chart.descendants(matching: .any).matching(NSPredicate(format: "label != ''")).count, 0, "\(name) speaks its values")
            }
            sync(name)
        }
    }

    private func dump(_ app: XCUIApplication) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        try? app.debugDescription.write(toFile: "\(dir)/tree.txt", atomically: true, encoding: .utf8)
    }

    private func sync(_ name: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(name)", contents: nil)
        let ack = "\(dir)/ack-\(name)"
        for _ in 0..<600 where !FileManager.default.fileExists(atPath: ack) { Thread.sleep(forTimeInterval: 0.25) }
    }
}
