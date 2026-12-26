import XCTest

/// Touches a drawn Canvas with real fingers against a wheeld that
/// `.claude/skills/project-verify/tools/ios-canvas-touch.sh` set up: one space whose first grid pane is the touch
/// fixture (a heading, a 300 pt Canvas that counts its pointer events, rows enough to scroll) and whose second is an
/// agent. One finger, two fingers and a pinch on the Canvas reach the script and move neither the page nor the pager;
/// a drag that starts on the header or on the rows still changes pane and scrolls. At each step the test writes
/// `<sync>/step-<name>` and waits for the script's `<sync>/ack-<name>`; the script reads the fixture's state from phone.log.
@MainActor
final class CanvasTouchUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
    }

    func testCanvasOwnsItsTouches() throws {
        let pair = try XCTUnwrap(env["WHEEL_PAIR_JSON"], "WHEEL_PAIR_JSON")
        app = .paired(pair)
        app.launchEnvironment["WHEEL_NOTIFICATIONS"] = "off"
        app.launch()
        app.openSpace()
        expectPages("[grid] grid")
        let heading = app.staticTexts["Touch fixture"]
        XCTAssertTrue(heading.waitForExistence(timeout: 20), "the fixture's heading shows")
        Thread.sleep(forTimeInterval: 1)
        let top = heading.frame.minY
        // The Canvas is the 300 pt under the heading.
        let c = CGPoint(x: app.frame.midX, y: heading.frame.maxY + 150)
        sync("loaded")

        // Case 1: one finger down the Canvas, then across it. Either would scroll the page or change pane.
        try fingers([(CGPoint(x: c.x, y: c.y + 90), CGPoint(x: c.x, y: c.y - 90))])
        try fingers([(CGPoint(x: c.x + 130, y: c.y), CGPoint(x: c.x - 130, y: c.y))])
        holdPages("[grid] grid")
        XCTAssertEqual(heading.frame.minY, top, accuracy: 0.5, "one finger on the Canvas left the page where it was")
        sync("one-finger")

        // Case 2: two fingers up the Canvas, then across it.
        try fingers([(CGPoint(x: c.x - 40, y: c.y + 90), CGPoint(x: c.x - 40, y: c.y - 90)),
                     (CGPoint(x: c.x + 40, y: c.y + 90), CGPoint(x: c.x + 40, y: c.y - 90))])
        try fingers([(CGPoint(x: c.x + 90, y: c.y - 30), CGPoint(x: c.x - 90, y: c.y - 30)),
                     (CGPoint(x: c.x + 90, y: c.y + 30), CGPoint(x: c.x - 90, y: c.y + 30))])
        holdPages("[grid] grid")
        XCTAssertEqual(heading.frame.minY, top, accuracy: 0.5, "two fingers on the Canvas left the page where it was")
        sync("two-finger")

        // Case 3: a pinch open, from 60 pt apart to 240 pt apart.
        try fingers([(CGPoint(x: c.x - 30, y: c.y), CGPoint(x: c.x - 120, y: c.y)),
                     (CGPoint(x: c.x + 30, y: c.y), CGPoint(x: c.x + 120, y: c.y))])
        holdPages("[grid] grid")
        XCTAssertEqual(heading.frame.minY, top, accuracy: 0.5, "a pinch on the Canvas left the page where it was")
        sync("pinch")

        // Case 4: a drag along the page header changes pane, and the agent page swipes back.
        let title = app.pageTitle
        XCTAssertTrue(title.waitForExistence(timeout: 5), "the page header shows")
        flick(from: CGPoint(x: title.frame.maxX - 10, y: title.frame.midY), to: CGPoint(x: title.frame.maxX - 260, y: title.frame.midY))
        expectPages("grid [grid]")
        flick(from: CGPoint(x: c.x - 150, y: c.y), to: CGPoint(x: c.x + 150, y: c.y))
        expectPages("[grid] grid")
        // A drag that starts on the rows under the Canvas scrolls the page, and a sideways one there changes pane.
        let rows = heading.frame.maxY + 300 + 120
        flick(from: CGPoint(x: c.x, y: rows + 100), to: CGPoint(x: c.x, y: rows - 100))
        XCTAssertTrue(waitUntil { !heading.exists || heading.frame.minY < top - 50 }, "a drag on the rows scrolled the page")
        sync("scrolled")
        flick(from: CGPoint(x: c.x, y: rows - 100), to: CGPoint(x: c.x, y: rows + 300))
        XCTAssertTrue(waitUntil { heading.exists && abs(heading.frame.minY - top) < 0.5 }, "a drag down on the rows brought the page back")
        flick(from: CGPoint(x: c.x + 150, y: rows), to: CGPoint(x: c.x - 150, y: rows))
        expectPages("grid [grid]")
        flick(from: CGPoint(x: c.x - 150, y: c.y), to: CGPoint(x: c.x + 150, y: c.y))
        expectPages("[grid] grid")
        sync("outside")

        // A sideways drag on a view with a drag gesture stays with the view.
        let handle = app.staticTexts["drag me"]
        XCTAssertTrue(handle.waitForExistence(timeout: 5), "the draggable view shows")
        flick(from: CGPoint(x: handle.frame.midX, y: handle.frame.midY), to: CGPoint(x: handle.frame.midX + 220, y: handle.frame.midY))
        holdPages("[grid] grid")
        flick(from: CGPoint(x: handle.frame.midX, y: handle.frame.midY), to: CGPoint(x: handle.frame.midX - 20, y: handle.frame.midY))
        holdPages("[grid] grid")
        sync("drag-view")

        // So does one on a scene Canvas, the 40 pt under row 9.
        let above = app.staticTexts["row 9"]
        XCTAssertTrue(above.waitForExistence(timeout: 5), "the row over the scene shows")
        flick(from: CGPoint(x: c.x - 100, y: above.frame.maxY + 28), to: CGPoint(x: c.x + 120, y: above.frame.maxY + 28))
        holdPages("[grid] grid")

        // Case 5: the script takes the app off screen while a finger rests on the Canvas, so iOS cancels the touch.
        mark("holding")
        app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: c.x, dy: c.y)).press(forDuration: 6)
        sync("cancelled")
        app.activate()
        XCTAssertTrue(heading.waitForExistence(timeout: 10), "the app is back")
        Thread.sleep(forTimeInterval: 1)
        try fingers([(c, c)], seconds: 0.1)
        sync("after")
    }

    // MARK: fingers

    /// One fast finger that lifts while moving, as a swipe does.
    private func flick(from: CGPoint, to: CGPoint) {
        let origin = app.coordinate(withNormalizedOffset: .zero)
        origin.withOffset(CGVector(dx: from.x, dy: from.y))
            .press(forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: to.x, dy: to.y)), withVelocity: .fast, thenHoldForDuration: 0)
        Thread.sleep(forTimeInterval: 0.4)
    }

    private typealias InitTouch = @convention(c) (AnyObject, Selector, CGPoint, Double) -> Unmanaged<AnyObject>
    private typealias MoveTouch = @convention(c) (AnyObject, Selector, CGPoint, Double) -> Void
    private typealias LiftTouch = @convention(c) (AnyObject, Selector, Double) -> Void
    private typealias Synthesize = @convention(c) (AnyObject, Selector, AnyObject, @escaping @convention(block) (Bool, NSError?) -> Void) -> Void

    /// Fingers that land together, each moving in a straight line from its first point to its second over `seconds`,
    /// and lift together. XCTest's public gestures move one finger, or pinch about an element's centre; this builds the
    /// event from XCTest's own `XCPointerEventPath` and `XCSynthesizedEventRecord`, which they are made of.
    private func fingers(_ paths: [(CGPoint, CGPoint)], seconds: Double = 0.6) throws {
        let pathClass: AnyClass = try XCTUnwrap(NSClassFromString("XCPointerEventPath"), "this Xcode's XCTest has XCPointerEventPath")
        let recordClass: AnyClass = try XCTUnwrap(NSClassFromString("XCSynthesizedEventRecord"), "this Xcode's XCTest has XCSynthesizedEventRecord")
        let (initSel, moveSel, liftSel) = (NSSelectorFromString("initForTouchAtPoint:offset:"), NSSelectorFromString("moveToPoint:atOffset:"), NSSelectorFromString("liftUpAtOffset:"))
        let (nameSel, addSel, synthSel) = (NSSelectorFromString("initWithName:"), NSSelectorFromString("addPointerEventPath:"), NSSelectorFromString("synthesizeEvent:completion:"))
        for sel in [initSel, moveSel, liftSel] { XCTAssertTrue(pathClass.instancesRespond(to: sel), "XCPointerEventPath has \(sel)") }
        for sel in [nameSel, addSel] { XCTAssertTrue(recordClass.instancesRespond(to: sel), "XCSynthesizedEventRecord has \(sel)") }
        let alloc = NSSelectorFromString("alloc")
        let blank = try XCTUnwrap((recordClass as AnyObject).perform(alloc)?.takeUnretainedValue())
        let record = try XCTUnwrap(blank.perform(nameSel, with: "fingers" as NSString)?.takeUnretainedValue())
        let steps = 24
        for (from, to) in paths {
            let raw = try XCTUnwrap((pathClass as AnyObject).perform(alloc)?.takeUnretainedValue())
            let path = unsafeBitCast(class_getMethodImplementation(pathClass, initSel), to: InitTouch.self)(raw, initSel, from, 0).takeUnretainedValue()
            let move = unsafeBitCast(class_getMethodImplementation(pathClass, moveSel), to: MoveTouch.self)
            for i in 1...steps {
                let t = Double(i) / Double(steps)
                move(path, moveSel, CGPoint(x: from.x + (to.x - from.x) * t, y: from.y + (to.y - from.y) * t), 0.1 + seconds * t)
            }
            unsafeBitCast(class_getMethodImplementation(pathClass, liftSel), to: LiftTouch.self)(path, liftSel, 0.1 + seconds + 0.1)
            _ = record.perform(addSel, with: path)
        }
        let synthesizer = try XCTUnwrap(XCUIDevice.shared.perform(NSSelectorFromString("eventSynthesizer"))?.takeUnretainedValue(), "XCUIDevice has an event synthesizer")
        XCTAssertTrue(synthesizer.responds(to: synthSel), "the event synthesizer has \(synthSel)")
        let done = expectation(description: "the fingers were sent")
        nonisolated(unsafe) var failure: NSError?
        let synthesize = unsafeBitCast(class_getMethodImplementation(object_getClass(synthesizer), synthSel), to: Synthesize.self)
        synthesize(synthesizer, synthSel, record) { _, error in
            failure = error
            done.fulfill()
        }
        wait(for: [done], timeout: 30)
        XCTAssertNil(failure, "the fingers were sent")
        Thread.sleep(forTimeInterval: 0.4)
    }

    // MARK: pages and sync

    private func pagesValue() -> String {
        app.descendants(matching: .any)["pages"].value as? String ?? "nil"
    }

    private func expectPages(_ value: String) {
        let pages = app.descendants(matching: .any)["pages"]
        XCTAssertTrue(pages.waitForExistence(timeout: 10), "the pages element is behind the pager")
        XCTAssertTrue(waitUntil { pagesValue() == value }, "pages read '\(value)', have '\(pagesValue())'")
    }

    /// The pages read `value` now and still do after the pager would have settled on another page.
    private func holdPages(_ value: String) {
        let deadline = Date().addingTimeInterval(2)
        while Date() < deadline {
            XCTAssertEqual(pagesValue(), value, "the pane did not change")
            Thread.sleep(forTimeInterval: 0.2)
        }
    }

    /// Polls up to 15 s for `condition`.
    private func waitUntil(_ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(15)
        while Date() < deadline {
            if condition() { return true }
            Thread.sleep(forTimeInterval: 0.25)
        }
        return condition()
    }

    /// Tells the script the test reached `step`, without waiting for it.
    private func mark(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        FileManager.default.createFile(atPath: "\(dir)/step-\(step)", contents: nil)
    }

    private func sync(_ step: String) {
        guard let dir = env["WHEEL_SYNC_DIR"] else { return }
        mark(step)
        let ack = "\(dir)/ack-\(step)"
        // The script reads phone.log off the simulator for each check, which takes minutes on a loaded Mac.
        let deadline = Date().addingTimeInterval(300)
        while !FileManager.default.fileExists(atPath: ack) && Date() < deadline { Thread.sleep(forTimeInterval: 0.2) }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ack), "the script acknowledged \(step)")
    }
}
