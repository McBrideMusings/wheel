import XCTest

/// Types `@` in the agent chat's message box, against the two wheelds
/// `.claude/skills/project-verify/tools/ios-mention.sh` set up: "dev" holds space "wheel" (the fake agent's pane and a
/// terminal "build logs") and space "other" (a terminal "deploy watch"); "mac" holds a terminal "remote logs".
@MainActor
final class MentionListUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    private var field: XCUIElement { app.textViews["composer text"] }

    /// Launches as `environment` says and opens the space with the agent; a relaunch keeps the pairing.
    private func open(_ environment: [String: String]) {
        app.launchEnvironment = environment
        app.launch()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow"]
        if allow.waitForExistence(timeout: 5) { allow.tap() }
        app.openSpace("wheel")
        XCTAssertTrue(field.waitForExistence(timeout: 20), "the chat has its message box")
    }

    private func row(_ name: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH 'mention ' AND label CONTAINS %@", name)).firstMatch
    }

    private func delete(_ count: Int) { field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: count)) }

    private var text: String { field.value as? String ?? "" }

    func testAtListsPicksAndSends() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        let second = try XCTUnwrap(env["WHEEL_PAIR_SECOND"], "WHEEL_PAIR_SECOND")
        app = .paired("[\(pair),\(second)]")
        open(app.launchEnvironment)
        field.tap()

        field.typeText("see @")
        let opened = row("build logs").waitForExistence(timeout: 20)
        shot("open")
        XCTAssertTrue(opened, "`@` opens the pane list")
        XCTAssertFalse(row("deploy watch").exists || row("remote logs").exists, "a bare `@` lists only this space")
        XCTAssertLessThan(row("Claude").frame.minY, row("build logs").frame.minY, "agents list first")
        XCTAssertGreaterThanOrEqual(row("build logs").frame.height, 44, "a row is tall enough to tap")

        field.typeText("logs")
        XCTAssertTrue(row("remote logs").waitForExistence(timeout: 10), "typed words reach the other server")
        XCTAssertTrue(row("build logs").exists)
        XCTAssertFalse(row("deploy watch").exists, "and drop what does not match")
        shot("filter")

        delete(4)
        field.typeText("zzz")
        XCTAssertTrue(app.staticTexts["mention none"].waitForExistence(timeout: 5), "No match")
        delete(3)
        field.typeText("deploy")
        XCTAssertTrue(row("deploy watch").waitForExistence(timeout: 5), "a pane of another space")
        delete(6)

        field.typeText("remote")
        row("remote logs").tap()
        XCTAssertFalse(row("remote logs").exists, "the list closes")
        XCTAssertFalse(text.contains("@"), "the words became a chip: \(text)")
        shot("chip-remote")
        // The space after the chip, then the chip, whole.
        delete(2)
        XCTAssertEqual(text, "see ", "one delete takes the chip out")

        field.typeText("@build")
        XCTAssertTrue(row("build logs").waitForExistence(timeout: 5))
        row("build logs").tap()
        field.typeText("now")
        shot("chip")
        app.buttons["composer send"].tap()
        sleep(3)
        shot("sent")

        // The hardware keys come after the send: one hides the on-screen keyboard, which moves the message box
        // when typing brings it back, and a tap made while it moves misses.
        field.tap()
        field.typeText("@build")
        XCTAssertTrue(row("build logs").waitForExistence(timeout: 5))
        field.typeKey(.tab, modifierFlags: [])
        XCTAssertFalse(row("build logs").exists, "Tab takes the highlighted pane")
        XCTAssertFalse(text.contains("@"), "as a chip: \(text)")

        // A draft holding a reference block, as a message taken back or pasted does, shows its chip.
        app.terminate()
        open(["WHEEL_DRAFT": "look [pane dev/p9]\n\nwheel-pane: dev x p9 - \"old logs\"\nshot: wheel pane shot p9 <file.png>"])
        let chipped = NSPredicate { _, _ in !self.text.contains("wheel-pane") && self.text.hasPrefix("look ") }
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: chipped, object: nil)], timeout: 20), .completed,
                       "the block is gone and the chip stands in its place: \(text)")
        // The box shrinks as the block leaves; the picture is of it at rest.
        sleep(3)
        shot("collapsed")
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/mention-\(name).png"))
    }
}
