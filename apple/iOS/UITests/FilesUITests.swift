import XCTest

/// Drives the iPhone Files pane (ADR-0068) with real taps and typing against a wheeld that
/// `.claude/skills/project-verify/tools/ios-files-pane.sh` set up: one space whose one pane is a Files pane on a folder
/// holding `notes.txt`, `doc.pdf`, `pic.png`, `app.ts` and `sub/inner.rs`, committed to git. The test writes `<sync>/step-<name>` after each step and waits
/// for `<sync>/ack-<name>`; shots go to `<shots>/files-<state>.png`.
final class FilesUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() { continueAfterFailure = false }

    func testFilesPane() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        app = .paired(pair)
        app.launch()
        allowNotifications()
        app.openSpace()

        // 1. The tree lists the folder; a tap on a folder opens it in place.
        let notes = app.buttons["file notes.txt"]
        XCTAssertTrue(notes.waitForExistence(timeout: 40), "the tree lists notes.txt")
        XCTAssertTrue(app.buttons["file doc.pdf"].exists, "the tree lists doc.pdf")
        app.buttons["file sub"].tap()
        XCTAssertTrue(app.buttons["file sub/inner.rs"].waitForExistence(timeout: 10), "the opened folder lists inner.rs")
        XCTAssertFalse(app.buttons["file .git"].exists, "the tree leaves out .git")
        XCTAssertFalse(app.buttons["files filter changed"].exists, "the tree has no Changed filter")
        shot("tree")
        sync("tree")

        // 2. A text file opens in the editor; typing marks it edited and Save writes it back.
        notes.tap()
        let editor = app.descendants(matching: .any)["files editor"]
        XCTAssertTrue(editor.waitForExistence(timeout: 10), "notes.txt opens in the editor")
        let save = app.buttons["files save"]
        XCTAssertTrue(save.exists && !save.isEnabled, "Save is off with no edits")
        editor.tap()
        app.typeText("phone ")
        XCTAssertTrue(waitFor { save.isEnabled }, "typing turns Save on")
        shot("edited")
        save.tap()
        XCTAssertTrue(waitFor { !save.isEnabled }, "a save turns Save off again")
        sync("saved")

        // 3. A write on the Mac while the file is open and unedited reloads it.
        sync("reloaded")

        // 4. Back with unsaved edits asks first; Save writes them and returns to the tree.
        editor.tap()
        app.typeText("kept ")
        XCTAssertTrue(waitFor { save.isEnabled }, "typing turns Save on again")
        app.buttons["files back"].tap()
        // The dialog keeps a copy of its buttons that cannot be tapped: take the one on screen.
        let saves = app.buttons.matching(identifier: "files leave save")
        XCTAssertTrue(saves.firstMatch.waitForExistence(timeout: 5), "back with edits asks to save or discard")
        let keep = try XCTUnwrap(saves.allElementsBoundByIndex.first { $0.isHittable }, "the prompt's Save is on screen")
        XCTAssertTrue(app.buttons["files leave discard"].exists, "the prompt offers Discard edits")
        shot("leaving")
        keep.tap()
        XCTAssertTrue(app.buttons["file doc.pdf"].waitForExistence(timeout: 10), "a save from the prompt returns to the tree")
        XCTAssertTrue(notes.isSelected, "the open file's row is highlighted in the tree")
        XCTAssertFalse(app.buttons["file doc.pdf"].isSelected, "another file's row is not")
        shot("file-open")
        sync("left")

        // 4b. A tap on the highlighted file shows it again as it was, with no read.
        notes.tap()
        XCTAssertTrue(editor.waitForExistence(timeout: 5), "the open file shows again")
        app.buttons["files back"].tap()
        XCTAssertTrue(app.buttons["file doc.pdf"].waitForExistence(timeout: 5), "back returns to the tree")
        sync("reshown")

        // 5. A PDF shows in Quick Look.
        app.buttons["file doc.pdf"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["files quick look"].waitForExistence(timeout: 15), "the PDF opens in Quick Look")
        Thread.sleep(forTimeInterval: 2)
        shot("pdf")
        sync("pdf")

        // 6. The Mac rewrites the PDF while it shows: Quick Look shows the new copy.
        sync("pdf-changed")
        Thread.sleep(forTimeInterval: 2)
        shot("pdf-changed")

        // 7. A picture draws as a picture.
        app.buttons["files back"].tap()
        app.buttons["file pic.png"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["files image"].waitForExistence(timeout: 15), "the PNG draws as a picture")
        shot("image")
        sync("image")

        // 8. A TypeScript file opens in the editor, though `.ts` also names an MPEG transport stream.
        app.buttons["files back"].tap()
        app.buttons["file app.ts"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["files editor"].waitForExistence(timeout: 15), "app.ts opens in the editor")
        shot("ts")
        sync("ts")

        // 9. A video plays in the player, streamed from wheeld rather than copied whole.
        app.buttons["files back"].tap()
        app.buttons["file clip.mp4"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["files player"].waitForExistence(timeout: 15), "clip.mp4 opens in the player")
        Thread.sleep(forTimeInterval: 2)
        shot("video")
        sync("video")

        // 10. An audio file plays the same way.
        app.buttons["files back"].tap()
        app.buttons["file tone.m4a"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["files player"].waitForExistence(timeout: 15), "tone.m4a opens in the player")
        Thread.sleep(forTimeInterval: 2)
        shot("audio")
        sync("audio")

        // 11. The Mac writes the open file while the phone holds edits: the bar shows, Keep mine writes the phone's text.
        app.buttons["files back"].tap()
        app.buttons["file conflict.txt"].tap()
        XCTAssertTrue(editor.waitForExistence(timeout: 10), "conflict.txt opens in the editor")
        editor.tap()
        app.typeText("phone edit ")
        XCTAssertTrue(waitFor { save.isEnabled }, "typing turns Save on")
        sync("conflict-edited")
        let bar = app.descendants(matching: .any)["files conflict"]
        XCTAssertTrue(bar.waitForExistence(timeout: 15), "a write on the Mac under unsaved edits raises the bar")
        shot("conflict")
        app.buttons["Diff"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["files diff view"].waitForExistence(timeout: 10), "Diff shows the disk's version against the editor's text")
        shot("diff")
        sync("diff-shown")
        app.buttons["Close diff"].tap()
        XCTAssertTrue(editor.waitForExistence(timeout: 10), "Close diff returns to the editor")
        app.buttons["Keep mine"].tap()
        XCTAssertTrue(waitFor { !bar.exists }, "Keep mine takes the bar away")
        sync("kept-mine")

        // 12. The same again, and Take theirs loads the Mac's text over the edits.
        editor.tap()
        app.typeText("second ")
        XCTAssertTrue(waitFor { save.isEnabled }, "typing turns Save on again")
        sync("conflict-edited-again")
        XCTAssertTrue(bar.waitForExistence(timeout: 15), "a second write raises the bar again")
        app.buttons["Take theirs"].tap()
        XCTAssertTrue(waitFor { !bar.exists && !save.isEnabled }, "Take theirs takes the bar away and drops the edits")
        shot("taken")
        sync("took-theirs")

        // 13. A file over 10 MB opens read-only at its first 10 MB.
        app.buttons["files back"].tap()
        app.buttons["file big.txt"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["files read only"].waitForExistence(timeout: 20), "big.txt is read-only")
        XCTAssertFalse(app.buttons["files save"].exists, "a read-only file has no Save")
        shot("big")
        sync("big")

        // 14. A Markdown file draws as a chat reply does; Source shows the text in the editor and Preview draws it again.
        app.buttons["files back"].tap()
        app.buttons["file notes.md"].tap()
        XCTAssertTrue(app.descendants(matching: .any)["files markdown"].waitForExistence(timeout: 15), "notes.md draws as Markdown")
        shot("markdown")
        app.buttons["files source"].tap()
        XCTAssertTrue(editor.waitForExistence(timeout: 10), "Source shows the text in the editor")
        shot("markdown-source")
        app.buttons["files source"].tap()
        XCTAssertTrue(app.staticTexts["Heading"].waitForExistence(timeout: 10), "Preview draws it again")
        shot("markdown-preview")
        sync("markdown")
    }

    private func waitFor(_ timeout: TimeInterval = 10, _ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if condition() { return true }
            Thread.sleep(forTimeInterval: 0.25)
        }
        return condition()
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        let png = XCUIScreen.main.screenshot().pngRepresentation
        try? png.write(to: URL(fileURLWithPath: "\(dir)/files-\(name).png"))
    }

    private func sync(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
        let ack = "\(dir)/ack-\(step)"
        let deadline = Date().addingTimeInterval(60)
        while !FileManager.default.fileExists(atPath: ack) && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ack), "the script acknowledged \(step)")
    }

    private func allowNotifications() {
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }
    }
}
