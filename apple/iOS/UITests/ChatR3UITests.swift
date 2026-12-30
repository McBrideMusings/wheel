import XCTest

/// Drives the agent chat's Racks look (wheel-grl9.2.4, R3) with real taps, against a wheeld that
/// `.claude/skills/project-verify/tools/ios-chat-r3.sh` set up: one space holding the fake agent's pane, then a terminal.
/// The script passes `WHEEL_PAIR_JSON`, `WHEEL_SYNC_DIR` and `WHEEL_SHOTS` as TEST_RUNNER_ variables; at each step the test writes `<sync>/step-<name>` and waits for the
/// script's `<sync>/ack-<name>`, and the script makes the agent work or ask in between.
@MainActor
final class ChatR3UITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    func testChat() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        app = .paired(pair)
        app.launch()
        allowNotifications()
        app.openSpace()

        // The header: a 44pt round back button, the left-aligned tile and name, and the pill with the panes stack and •••.
        let back = app.buttons["page back"], header = app.pageTitle
        let ring = app.buttons["context ring"], stack = app.buttons["panes button"], more = app.paneMenu
        XCTAssertTrue(header.waitForExistence(timeout: 20), "the chat has its header")
        XCTAssertTrue(back.exists && stack.exists && more.exists, "back, the panes stack and ••• are in the header")
        XCTAssertEqual(back.frame.width, 44, accuracy: 0.5, "the back button is 44 wide")
        XCTAssertEqual(back.frame.height, 44, accuracy: 0.5, "the back button is 44 tall")
        XCTAssertLessThan(back.frame.maxX, header.frame.minX, "back sits left of the title")
        XCTAssertLessThan(header.frame.maxX, stack.frame.minX, "the panes stack sits right of the title")
        XCTAssertLessThan(abs(back.frame.midY - stack.frame.midY), 1, "the header's controls share a line")
        // The title's label holds the name and `space · session · machine`.
        let title = String(header.label.split(separator: ",").first ?? "")
        XCTAssertEqual(title, "Fix the parser", "the header names the pane: \(header.label)")
        XCTAssertTrue(header.label.contains(" · "), "the second line is space, session and machine: \(header.label)")

        // Idle and empty (§4.6): the placeholder names the pane, and the action button is Voice.
        let field = app.textViews.firstMatch
        XCTAssertTrue(app.staticTexts["Reply to \(title) or hold to talk"].waitForExistence(timeout: 10), "the idle placeholder")
        let voice = app.buttons["voice mode"], send = app.buttons["composer send"], stop = app.buttons["composer stop"]
        XCTAssertTrue(voice.waitForExistence(timeout: 10), "an empty, idle composer's action button is Voice")
        XCTAssertFalse(send.exists || stop.exists, "no Send or Stop while idle and empty")
        let plus = app.buttons["Attach"], model = app.buttons["model menu"], mic = app.buttons["dictate"]
        // Nobody is writing: one row, +, the placeholder, the mic and the action button.
        XCTAssertTrue(plus.exists && mic.exists, "the closed composer holds + and the mic")
        XCTAssertFalse(model.exists || ring.exists, "the closed composer has no model pill or ring")
        XCTAssertLessThan(abs(plus.frame.midY - field.frame.midY), 4, "+ shares the field's line")
        XCTAssertLessThan(abs(mic.frame.midY - field.frame.midY), 4, "the mic shares the field's line")
        XCTAssertFalse(app.buttons["hide keyboard"].exists, "row 2 has no hide-keyboard button")
        shot("idle-empty")
        // A tap on the name opens the pane's info.
        header.tap()
        let info = app.buttons["Copy Pane"]
        XCTAssertTrue(info.waitForExistence(timeout: 5), "the name opens Pane info")
        XCTAssertFalse(app.buttons["Copy Weekly"].exists, "Pane info holds no usage limit")
        // It opens at half height, and a swipe up takes the rest.
        sleep(1)
        let half = info.frame.minY
        XCTAssertGreaterThan(half, app.frame.height * 0.45, "Pane info opens at half height")
        shot("pane-info")
        info.tap()
        // The tick stays 1.5 s; the shot waits out the row's press shade first.
        usleep(400_000)
        shot("pane-info-copied")
        drag(info, to: 0.1)
        sleep(1)
        XCTAssertLessThan(info.frame.minY, half - 100, "a swipe up makes it tall")
        shot("pane-info-tall")
        drag(info, to: 0.98)
        XCTAssertTrue(waitGone(info), "a swipe down closes Pane info")
        // ⋯ holds the pane's actions and the space's.
        more.tap()
        XCTAssertTrue(app.buttons["Rename Space"].waitForExistence(timeout: 5), "⋯ holds the space's actions")
        XCTAssertTrue(app.buttons["Pane info"].exists, "and the pane's")
        // The composer's own voice button behind the menu is labelled "Voice mode" too, so only a tappable one counts.
        for title in ["Voice mode", "Pin", "Settings"] {
            XCTAssertFalse(app.buttons.matching(identifier: title).allElementsBoundByIndex.contains { $0.isHittable }, "the menu has no \(title)")
        }
        shot("pane-menu")
        app.buttons["Rename Space"].tap()
        let rename = app.alerts["Rename space"]
        let asked = rename.waitForExistence(timeout: 5)
        shot("rename-space")
        XCTAssertTrue(asked, "Rename Space asks for the name")
        rename.buttons["Cancel"].tap()
        XCTAssertTrue(waitGone(rename), "Cancel closes the question")
        // A tap in the field opens the composer: the model pill and the ring join, under the field.
        field.tap()
        XCTAssertTrue(model.waitForExistence(timeout: 5) && ring.exists, "the open composer holds the model pill and the ring")
        // An element's frame is its hit area, which reaches past the 40pt circle it draws, so the order is by centres.
        XCTAssertLessThan(plus.frame.midX, model.frame.midX, "+ then the model pill")
        XCTAssertLessThan(model.frame.midX, ring.frame.midX, "the model pill then the ring")
        XCTAssertLessThan(ring.frame.midX, mic.frame.midX, "the ring then the mic")
        XCTAssertGreaterThanOrEqual(voice.frame.midX - mic.frame.midX, 40, "the mic then the action button, a circle apart")
        XCTAssertGreaterThan(model.frame.minY, field.frame.maxY - 1, "row 2 sits under the field")
        XCTAssertGreaterThanOrEqual(app.keyboards.firstMatch.frame.minY - voice.frame.maxY, 16, "the box's 8 pt inset, then a gap over the keyboard")
        shot("composer-open")
        let actionSlot = voice.frame
        // The model pill opens the agent's settings sheet (R12 restyles it).
        model.tap()
        XCTAssertTrue(app.buttons["model picker"].waitForExistence(timeout: 5), "the model pill opens the settings sheet")
        XCTAssertFalse(app.buttons["Copy Pane"].exists, "the settings sheet holds no pane info")
        app.buttons["settings done"].tap()
        XCTAssertTrue(waitGone(app.buttons["model picker"]), "Done closes the sheet")
        sync("idle")

        // A draft: the action button is Send, in the same place.
        field.tap()
        field.typeText("hello")
        XCTAssertTrue(send.waitForExistence(timeout: 5), "a draft's action button is Send")
        XCTAssertFalse(voice.exists, "no Voice with a draft")
        XCTAssertEqual(send.frame.midX, actionSlot.midX, accuracy: 0.5, "Send sits where Voice sat")
        shot("draft")
        send.tap()
        XCTAssertTrue(waitUntil { self.app.staticTexts["Reply to \(title) or hold to talk"].exists }, "sending empties the field")
        // A tap on the conversation hides the keyboard.
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.25)).tap()
        XCTAssertTrue(waitUntil { !self.app.keyboards.firstMatch.exists }, "the keyboard is down")
        sync("sent")

        // Working (the script started a held turn): Stop, and the queue placeholder.
        XCTAssertTrue(stop.waitForExistence(timeout: 15), "a working agent's action button is Stop")
        XCTAssertTrue(app.staticTexts["Queue for after this turn…"].exists, "the working placeholder")
        XCTAssertEqual(stop.frame.midX, actionSlot.midX, accuracy: 0.5, "Stop sits where Voice sat")
        shot("working")
        stop.tap()
        XCTAssertTrue(voice.waitForExistence(timeout: 15), "Stop ends the turn and Voice comes back")
        sync("stopped")

        // A permission (the script made the agent ask): the card sits above the composer and never in the transcript,
        // the status line says Waiting on you, and the action button is gone.
        let card = app.otherElements["permission strip"]
        XCTAssertTrue(card.waitForExistence(timeout: 20), "the permission strip shows")
        XCTAssertTrue(app.staticTexts["Waiting on you"].exists, "the status line says Waiting on you")
        XCTAssertFalse(voice.exists || send.exists || stop.exists, "no action button while a permission waits")
        XCTAssertLessThanOrEqual(card.frame.maxY, field.frame.minY, "the card is above the composer")
        // The pages are a collection view too, so the transcript is the one inside the agent pane.
        let pane = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH %@", "agent pane ")).firstMatch
        let transcript = pane.collectionViews.firstMatch
        XCTAssertTrue(transcript.exists, "the agent pane has its transcript")
        XCTAssertFalse(transcript.descendants(matching: .any)["permission strip"].exists, "the card is not in the transcript")
        XCTAssertGreaterThanOrEqual(card.frame.minY, transcript.frame.maxY - 1, "the card sits under the transcript")
        shot("permission-pending")
        // A tap anywhere but Deny and Allow opens the whole request; closing it leaves the request waiting.
        card.coordinate(withNormalizedOffset: CGVector(dx: 0.4, dy: 0.5)).tap()
        XCTAssertTrue(app.descendants(matching: .any)["request sheet"].waitForExistence(timeout: 5), "a tap on the strip opens the request")
        shot("permission-sheet")
        // The request is described, so a subagent asked: "<pane name>, <subagent>".
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "\(title), ")).firstMatch.exists, "the sheet names the pane that asks")
        app.swipeDown(velocity: .fast)
        XCTAssertTrue(waitGone(app.descendants(matching: .any)["request sheet"]), "the sheet closes")
        XCTAssertTrue(card.exists, "the request still waits")
        card.buttons["Allow"].tap()
        XCTAssertTrue(waitGone(card), "Allow takes the card away")
        XCTAssertTrue(voice.waitForExistence(timeout: 15), "the action button returns")
        XCTAssertFalse(app.staticTexts["Waiting on you"].exists, "the status line goes")
        sync("allowed")

        // The tool row (§4.4): the call the agent asked about, 36 tall at least.
        // The finished turn's calls fold into one row ("Worked for 1.8s"), the collapsed group.
        let tool = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Worked for")).firstMatch
        shot("collapsed-tool-group")
        XCTAssertTrue(tool.waitForExistence(timeout: 10), "the turn's calls are one tool row")
        XCTAssertGreaterThanOrEqual(tool.frame.height, 36, "a tool row is 36 tall")

        // The ring opens the usage card, and the panes stack the panes list.
        field.tap()
        XCTAssertTrue(ring.waitForExistence(timeout: 5), "the open composer shows the ring")
        ring.tap()
        XCTAssertTrue(app.descendants(matching: .any)["agent-card"].waitForExistence(timeout: 5), "the ring opens the usage card")
        shot("usage")
        app.swipeDown(velocity: .fast)
        XCTAssertTrue(waitGone(app.descendants(matching: .any)["agent-card"]), "the card closes")
        stack.tap()
        XCTAssertTrue(waitUntil { !stack.isHittable }, "the panes stack opens the panes list")
        sync("done")
    }

    private func waitUntil(_ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(15)
        while Date() < deadline {
            if condition() { return true }
            Thread.sleep(forTimeInterval: 0.25)
        }
        return condition()
    }

    private func waitGone(_ element: XCUIElement) -> Bool { waitUntil { !element.exists } }

    /// Drags `element` to `height`, a share of the screen from its top.
    private func drag(_ element: XCUIElement, to height: Double) {
        element.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            .press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: height)))
    }

    private func shot(_ name: String) {
        guard let dir = env["WHEEL_SHOTS"] else { return }
        let png = XCUIScreen.main.screenshot().pngRepresentation
        try? png.write(to: URL(fileURLWithPath: "\(dir)/chat-\(name).png"))
    }

    private func sync(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
        let ack = "\(dir)/ack-\(step)"
        let deadline = Date().addingTimeInterval(90)
        while !FileManager.default.fileExists(atPath: ack) && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ack), "the script acknowledged \(step)")
    }

    private func allowNotifications() {
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if allow.waitForExistence(timeout: 10) { allow.tap() }
    }
}
