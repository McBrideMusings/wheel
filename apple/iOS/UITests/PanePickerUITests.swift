import XCTest

/// Drives the pane picker (wheel-16sk.3) with real typing and taps, against a wheeld that
/// `.claude/skills/project-verify/tools/ios-pane-picker.sh` set up: one space with one empty pane, the gallery plugin
/// and a few artifacts. At each step the test writes `<sync>/step-<name>` and waits for the script's `<sync>/ack-<name>`.
@MainActor
final class PanePickerUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    func testPanePicker() throws {
        open()
        let field = app.textFields["picker field"]
        let count = app.staticTexts["picker count"]
        XCTAssertTrue(field.waitForExistence(timeout: 20), "an empty pane shows the picker")
        // The field takes the keyboard by itself.
        XCTAssertTrue(waitUntil { self.focused(field) }, "the field has the keyboard without a tap")
        XCTAssertTrue(listed(12), "everything is listed: \(field.placeholderValue ?? "")")
        XCTAssertEqual(count.label.replacingOccurrences(of: "\u{FE0E}", with: ""), "↩ Terminal")
        let folder = app.buttons["picker folder"]
        // The folder control spans the page like the quick buttons under the list: a margin of 16 each side.
        XCTAssertEqual(folder.frame.width, app.windows.firstMatch.frame.width - 32, accuracy: 1)
        Thread.sleep(forTimeInterval: 1)
        shot("rest")
        sync("rest")

        field.typeText("bead")
        XCTAssertTrue(waitUntil { count.label.hasPrefix("2 of ") }, "bead keeps two rows: \(count.label)")
        XCTAssertGreaterThan(row("artifact:project/bead-board").frame.minY, row("artifact:project/voice-beads").frame.minY,
                             "the best row is nearest the buttons")
        Thread.sleep(forTimeInterval: 1)
        shot("typing")
        sync("typing")

        clear(field, 4)
        field.typeText("xqzv")
        XCTAssertTrue(waitUntil { self.any("picker no match").exists })
        XCTAssertTrue(count.label.hasPrefix("0 of "))
        field.typeText("\n")
        XCTAssertTrue(waitUntil { self.focused(field) }, "Return with no match keeps the keyboard")
        Thread.sleep(forTimeInterval: 1)
        shot("no-match")
        sync("no-match")

        // An artifact whose title says something its name does not shows it as a second line.
        clear(field, 4)
        field.typeText("build")
        XCTAssertTrue(row("artifact:project/dash").waitForExistence(timeout: 5), "the title is searched")
        XCTAssertTrue(row("artifact:project/dash").label.contains("Build numbers"), row("artifact:project/dash").label)
        Thread.sleep(forTimeInterval: 1)
        shot("title")

        clear(field, 5)
        field.typeText("handbook")
        let mark = row("bookmark:https://example.org/docs")
        XCTAssertTrue(mark.waitForExistence(timeout: 5), "a bookmark is found by its title")
        shot("bookmark")
        mark.tap()
        sync("bookmark")

        XCTAssertTrue(field.waitForExistence(timeout: 20))
        XCTAssertTrue(waitUntil { self.focused(field) })
        field.typeText("gall")
        XCTAssertTrue(row("plugin:gallery/gallery").waitForExistence(timeout: 5))
        row("plugin:gallery/gallery").tap()
        sync("plugin")

        // The script empties the pane again: Return on the empty field opens Terminal.
        XCTAssertTrue(field.waitForExistence(timeout: 20))
        XCTAssertTrue(waitUntil { self.focused(field) }, "a pane emptied on screen takes the keyboard")
        field.typeText("\n")
        sync("terminal")

        // Emptied again: Return while typing opens the best row.
        XCTAssertTrue(field.waitForExistence(timeout: 20))
        XCTAssertTrue(waitUntil { self.focused(field) })
        field.typeText("voice")
        XCTAssertTrue(row("artifact:project/voice-beads").waitForExistence(timeout: 10))
        field.typeText("\n")
        sync("artifact")

        // Emptied again: the Browser button opens a browser pane at once.
        let browser = app.buttons["picker button browser"]
        XCTAssertTrue(browser.waitForExistence(timeout: 20))
        browser.tap()
        sync("browser")

        // Emptied again: the pane menu's Change kind does the same.
        XCTAssertTrue(field.waitForExistence(timeout: 20))
        app.buttons["Pane menu"].firstMatch.tap()
        app.buttons["Change kind"].tap()
        // The menu's item, not the picker's button of the same name behind it.
        app.buttons.matching(NSPredicate(format: "label == 'Browser' AND identifier != 'picker button browser'")).firstMatch.tap()
        sync("menu-browser")

        let claude = app.buttons["picker button agent:claude"]
        XCTAssertTrue(claude.waitForExistence(timeout: 20))
        claude.tap()
        sync("agent")
    }

    func testNoAgents() throws {
        open()
        let claude = app.buttons["picker button agent:claude"]
        XCTAssertTrue(claude.waitForExistence(timeout: 20), "an agent that was not found keeps its slot")
        XCTAssertFalse(claude.isEnabled)
        XCTAssertTrue(listed(9))
        Thread.sleep(forTimeInterval: 1)
        shot("no-agents")
        sync("no-agents")

        // With the keyboard up only the rows nearest the buttons show. A drag on the list reaches the rest.
        let bead = row("artifact:project/bead-board")
        let window = app.windows.firstMatch
        for _ in 0 ..< 5 where !(bead.exists && bead.isHittable) {
            window.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.2))
                .press(forDuration: 0.05, thenDragTo: window.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.6)))
        }
        XCTAssertTrue(bead.exists && bead.isHittable, "a drag on the list reaches the artifacts")
        shot("scrolled")
    }

    /// A wheeld with no `plugin_ls` (ADR-0050): no plugin group, everything else as before.
    func testNoPluginListing() throws {
        open()
        XCTAssertTrue(app.textFields["picker field"].waitForExistence(timeout: 20))
        XCTAssertTrue(listed(7))
        XCTAssertEqual(app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'picker row plugin:'")).count, 0)
        XCTAssertTrue(app.buttons["picker button terminal"].isEnabled)
        Thread.sleep(forTimeInterval: 1)
        shot("no-plugin-listing")
        sync("no-plugin-listing")
    }

    private func open() {
        app = .paired(env["WHEEL_PAIR_JSON"] ?? "")
        app.launchEnvironment["WHEEL_DROP_OPS"] = env["WHEEL_DROP_OPS"]
        app.launch()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }
        app.openSpace()
    }

    /// The field counts every choice. A row scrolled out of view is not built, so it cannot be asked for.
    private func listed(_ count: Int) -> Bool {
        waitUntil { self.app.textFields["picker field"].placeholderValue == "Search \(count)" }
    }

    private func row(_ id: String) -> XCUIElement { app.buttons["picker row \(id)"] }
    private func any(_ id: String) -> XCUIElement { app.descendants(matching: .any)[id] }
    private func focused(_ element: XCUIElement) -> Bool { element.exists && (element.value(forKey: "hasKeyboardFocus") as? Bool ?? false) }
    private func clear(_ field: XCUIElement, _ count: Int) {
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: count))
    }

    private func waitUntil(_ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(15)
        while Date() < deadline {
            if condition() { return true }
            Thread.sleep(forTimeInterval: 0.25)
        }
        return condition()
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/picker-\(name).png"))
    }

    private func sync(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
        let ack = "\(dir)/ack-\(step)"
        let deadline = Date().addingTimeInterval(90)
        while !FileManager.default.fileExists(atPath: ack) && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ack), "the script acknowledged \(step)")
    }
}
