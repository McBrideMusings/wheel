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

        // The header (§4.2): a 44pt round back button, the centred title pill and the pill with the overview button and •••.
        let back = app.buttons["agent back"], header = app.buttons["agent-header"]
        let ring = app.buttons["context ring"], overview = app.buttons["overview button"], more = app.buttons["agent more"]
        XCTAssertTrue(header.waitForExistence(timeout: 20), "the chat has its header")
        XCTAssertTrue(back.exists && overview.exists && more.exists, "back, overview and ••• are in the header")
        XCTAssertEqual(back.frame.width, 44, accuracy: 0.5, "the back button is 44 wide")
        XCTAssertEqual(back.frame.height, 44, accuracy: 0.5, "the back button is 44 tall")
        XCTAssertEqual(header.frame.height, 44, accuracy: 0.5, "the title pill is 44 tall")
        XCTAssertLessThan(back.frame.maxX, header.frame.minX, "back sits left of the title pill")
        XCTAssertLessThan(header.frame.maxX, overview.frame.minX, "the overview button sits right of the title pill")
        XCTAssertLessThan(abs(back.frame.midY - overview.frame.midY), 1, "the header's controls share a line")
        // The pill's label is "<title>, <space> · <harness>".
        let title = String(header.label.split(separator: ",").first ?? "")
        XCTAssertFalse(title.isEmpty, "the pill names the session: \(header.label)")
        XCTAssertTrue(header.label.contains(" · "), "the pill's second line is the space and harness: \(header.label)")

        // Idle and empty (§4.6): the placeholder names the session, and the action button is Voice.
        let field = app.textViews.firstMatch
        XCTAssertTrue(app.staticTexts["Reply to \(title) or hold to talk"].waitForExistence(timeout: 10), "the idle placeholder")
        let voice = app.buttons["voice mode"], send = app.buttons["composer send"], stop = app.buttons["composer stop"]
        XCTAssertTrue(voice.waitForExistence(timeout: 10), "an empty, idle composer's action button is Voice")
        XCTAssertFalse(send.exists || stop.exists, "no Send or Stop while idle and empty")
        let plus = app.buttons["Attach"], model = app.buttons["model menu"], mic = app.buttons["dictate"]
        XCTAssertTrue(plus.exists && model.exists && ring.exists && mic.exists, "row 2 holds +, the model pill, the ring and the mic")
        XCTAssertFalse(app.buttons["hide keyboard"].exists, "row 2 has no hide-keyboard button")
        shot("idle-empty")
        // An element's frame is its hit area, which reaches past the 40pt circle it draws, so the order is by centres.
        XCTAssertLessThan(plus.frame.midX, model.frame.midX, "+ then the model pill")
        XCTAssertLessThan(model.frame.midX, ring.frame.midX, "the model pill then the ring")
        XCTAssertLessThan(ring.frame.midX, mic.frame.midX, "the ring then the mic")
        XCTAssertGreaterThanOrEqual(voice.frame.midX - mic.frame.midX, 40, "the mic then the action button, a circle apart")
        XCTAssertGreaterThan(model.frame.minY, field.frame.maxY - 1, "row 2 sits under the field")
        let actionSlot = voice.frame
        // The model pill opens the agent's settings sheet (R12 restyles it).
        model.tap()
        XCTAssertTrue(app.buttons["model picker"].waitForExistence(timeout: 5), "the model pill opens the settings sheet")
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

        // The ring opens the usage card, and the title pill the panes list.
        ring.tap()
        XCTAssertTrue(app.descendants(matching: .any)["agent-card"].waitForExistence(timeout: 5), "the ring opens the usage card")
        shot("usage")
        app.swipeDown(velocity: .fast)
        XCTAssertTrue(waitGone(app.descendants(matching: .any)["agent-card"]), "the card closes")
        header.tap()
        XCTAssertTrue(waitUntil { !self.app.buttons["agent-header"].isHittable }, "the title pill opens the panes list")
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
