import XCTest

/// A refused server's own screen, against `ios-repair-host.sh`'s two wheelds: pairing the same one
/// again keeps unsaved file edits and chat drafts, a refused code drops nothing, and pairing
/// another one there drops all of the first. The script passes each wheeld's `WHEEL_ADDRESS_*`, the
/// pane ids (`WHEEL_CHAT`, `WHEEL_FILES` and their `_B` pairs), and answers each step with codes.
@MainActor
final class RepairHostUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() { continueAfterFailure = false }

    func testPairingARefusedHostAgain() throws {
        let a = try XCTUnwrap(env["WHEEL_ADDRESS_A"], "WHEEL_ADDRESS_A")
        let b = try XCTUnwrap(env["WHEEL_ADDRESS_B"], "WHEEL_ADDRESS_B")
        app = .paired(try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON"))
        app.launchEnvironment["WHEEL_NOTIFICATIONS"] = "off"
        app.launch()
        app.openSpace()

        let composer = app.textViews["composer text"]
        XCTAssertTrue(composer.waitForExistence(timeout: 30), "the chat has its message box")
        composer.tap()
        composer.typeText("draft for A")
        try show(pane: "WHEEL_FILES")
        app.buttons["file notes.txt"].tap()
        let editor = app.descendants(matching: .any)["files editor"]
        XCTAssertTrue(editor.waitForExistence(timeout: 10), "notes.txt opens")
        editor.tap()
        app.typeText("unsaved ")
        let save = app.buttons["files save"]
        XCTAssertTrue(wait(save, "isEnabled == true"), "the file has unsaved edits")
        shot("1-typed")

        // The script revokes the phone, then hands out a code for B with a wrong token and one for A.
        var codes = try sync("typed")
        let forget = app.buttons["forget server"]
        XCTAssertTrue(forget.waitForExistence(timeout: 60), "a revoked phone gets the server's own screen")
        let field = app.textFields["host field"]
        let hint = app.staticTexts["host hint"]
        field.tap()
        field.typeText("\(b)\n")
        field.typeText("\(codes[0])\n")
        XCTAssertTrue(wait(hint, "label CONTAINS 'refused'"), hint.label)
        shot("2-refused-code")
        app.buttons["Back"].tap()
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: b.count))
        field.typeText("\(a)\n")
        field.typeText("\(codes[1])\n")
        XCTAssertTrue(forget.waitForNonExistence(timeout: 40), "the same server pairs again")
        try show(pane: "WHEEL_FILES")
        XCTAssertTrue(editor.waitForExistence(timeout: 10), "the edited file is still open")
        XCTAssertTrue(save.isEnabled, "the edits are still unsaved")
        shot("3-same-file")
        // The editor exposes no text: the script reads what Save writes on A.
        save.tap()
        XCTAssertTrue(wait(save, "isEnabled == false"), "A takes the save")
        try show(pane: "WHEEL_CHAT")
        XCTAssertTrue(composer.waitForExistence(timeout: 10))
        XCTAssertEqual(composer.value as? String, "draft for A", "the draft stayed")
        shot("4-same-draft")

        // Revoked again, then paired with another server from the same screen.
        codes = try sync("same")
        XCTAssertTrue(forget.waitForExistence(timeout: 60), "a second revoke shows the screen again")
        field.tap()
        field.typeText("\(b)\n")
        field.typeText("\(codes[0])\n")
        XCTAssertTrue(forget.waitForNonExistence(timeout: 40), "B pairs from A's screen")
        let space = app.buttons["space other"]
        if space.waitForExistence(timeout: 5) { space.tap() }
        try show(pane: "WHEEL_CHAT_B")
        XCTAssertTrue(composer.waitForExistence(timeout: 20))
        XCTAssertFalse((composer.value as? String ?? "").contains("draft for A"), "A's draft is gone: \(String(describing: composer.value))")
        shot("5-other-chat")
        try show(pane: "WHEEL_FILES_B")
        XCTAssertTrue(app.buttons["file notes.txt"].waitForExistence(timeout: 10), "B's Files pane lists its folder, with no file open")
        XCTAssertFalse(editor.exists, "A's editor is gone")
        shot("6-other-files")
        _ = try sync("other")
    }

    /// Show the pane the environment names under `variable`, through the panes list.
    private func show(pane variable: String) throws {
        let id = try XCTUnwrap(env[variable], variable)
        let opener = app.panesOpener
        XCTAssertTrue(opener.waitForExistence(timeout: 30), "the page has its panes button")
        opener.tap()
        let row = app.buttons["pane row \(id)"]
        XCTAssertTrue(row.waitForExistence(timeout: 10), "the list has pane \(id)")
        row.tap()
        sleep(1)
    }

    private func wait(_ element: XCUIElement, _ format: String) -> Bool {
        XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: NSPredicate(format: format), object: element)], timeout: 30) == .completed
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        sleep(1)
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(dir)/repair-\(name).png"))
    }

    /// Say `step` is reached and return the lines the script answers with.
    private func sync(_ step: String) throws -> [String] {
        let dir = try XCTUnwrap(env["WHEEL_SYNC_DIR"], "WHEEL_SYNC_DIR")
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
        let ack = "\(dir)/ack-\(step)"
        let deadline = Date().addingTimeInterval(90)
        while !FileManager.default.fileExists(atPath: ack) && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        return try String(contentsOfFile: ack, encoding: .utf8).split(separator: "\n").map(String.init)
    }
}
