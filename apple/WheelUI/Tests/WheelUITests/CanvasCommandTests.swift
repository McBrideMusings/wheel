import Foundation
import SwiftUI
import Testing
import WheelKit
@testable import WheelUI
import WheelLuau

private func cmds(_ json: String) throws -> [JSONValue] {
    try JSONDecoder().decode([JSONValue].self, from: Data(json.utf8))
}

private func close(_ a: (Double, Double, Double, Double)?, _ b: (Double, Double, Double, Double)) -> Bool {
    guard let a else { return false }
    return abs(a.0 - b.0) < 0.002 && abs(a.1 - b.1) < 0.002 && abs(a.2 - b.2) < 0.002 && abs(a.3 - b.3) < 0.002
}

@Suite struct CanvasCommandParsingTests {
    @Test func coloursParse() {
        #expect(canvasParseColor("fg") != nil)
        #expect(canvasParseColor("accent") != nil)
        #expect(close(canvasRGBA("#f00"), (1, 0, 0, 1)))
        #expect(close(canvasRGBA("#f008"), (1, 0, 0, 136.0 / 255)))
        #expect(close(canvasRGBA("#336699"), (0.2, 0.4, 0.6, 1)))
        #expect(close(canvasRGBA("#33669980"), (0.2, 0.4, 0.6, 128.0 / 255)))
        #expect(close(canvasRGBA("rgb(255, 0, 51)"), (1, 0, 0.2, 1)))
        #expect(close(canvasRGBA("rgba(255, 0, 51, 0.5)"), (1, 0, 0.2, 0.5)))
        #expect(close(canvasRGBA("white"), (1, 1, 1, 1)))
        #expect(close(canvasRGBA("transparent"), (0, 0, 0, 0)))
        #expect(canvasParseColor("red") != nil)
        for junk in ["", "nonsense", "#12", "#12345", "#ggg", "rgb(1,2)", "rgb(a,b,c)"] {
            #expect(canvasRGBA(junk) == nil, "\(junk)")
        }
        #expect(canvasParseColor("nonsense") == nil)
    }

    @Test func everyCommandParses() throws {
        let list = try cmds(#"""
        [["set","fillStyle","red"],["set","strokeStyle","#fff"],["set","lineWidth",3],["set","font","12px serif"],["set","globalAlpha",0.5],
         ["beginPath"],["moveTo",1,2],["lineTo",3,4],["bezierCurveTo",1,2,3,4,5,6],["quadraticCurveTo",1,2,3,4],
         ["arc",1,2,3,0,6.28,false],["rect",1,2,3,4],["roundRect",1,2,3,4,5],["closePath"],["fill"],["stroke"],["save"],["restore"],
         ["translate",1,2],["scale",1,2],["rotate",0.5],["fillText","hi",1,2],["drawImage",{"image":"k"},1,1,0,0,1,1],["drawImageUrl","file:///a.png",1,2,3,4]]
        """#)
        #expect(canvasCommands(list) == [
            .fillStyle("red"), .strokeStyle("#fff"), .lineWidth(3), .font("12px serif"), .globalAlpha(0.5),
            .beginPath, .moveTo(1, 2), .lineTo(3, 4), .bezierCurveTo(1, 2, 3, 4, 5, 6), .quadraticCurveTo(1, 2, 3, 4),
            .arc(1, 2, 3, 0, 6.28, false), .rect(1, 2, 3, 4), .roundRect(1, 2, 3, 4, 5), .closePath, .fill, .stroke, .save, .restore,
            .translate(1, 2), .scale(1, 2), .rotate(0.5), .fillText("hi", 1, 2), .drawImage("k", 1, 1, 0, 0, 1, 1), .drawImageUrl("file:///a.png", 1, 2, 3, 4),
        ])
    }

    @Test func badCommandsAreDropped() throws {
        let list = try cmds(#"""
        [["moveTo",1],["moveTo",1,2,3],["moveTo","a",2],["lineTo"],["rect",1,2,3],["arc",1,2,3,0,1],["arc",1,2,3,0,1,"no"],
         ["fillText",1,2,3],["fillText","t","x",2],["fillStyle","red"],["set","fillStyle",3],["set","lineWidth","3"],["set","bogus",1],
         ["set","fillStyle"],["beginPath",1],["save",0],["drawImage",{"image":"k"},0,1,0,0,1,1],["drawImage",{"image":"k"},1,1,0,0],["drawImage","AA==",1,1,0,0,1,1],["drawImageUrl","u",1,2,3],["drawImageUrl",5,1,2,3,4],["nope"],[],"text",
         ["fill"]]
        """#)
        #expect(canvasCommands(list) == [.fill])
    }
}

@Suite struct CanvasPlayerTests {
    func play(_ json: String) throws -> CanvasPlayer {
        CanvasPlayer(canvasCommands(try cmds(json)), fg: .primary)
    }

    @Test func transformsMapPathPoints() throws {
        let p = try play(#"[["translate",10,20],["scale",2,2],["beginPath"],["rect",0,0,5,5]]"#)
        #expect(p.path.boundingRect == CGRect(x: 10, y: 20, width: 10, height: 10))
    }

    @Test func anArcContinuesTheSubpath() throws {
        // A pie wedge: centre, a quarter arc from 0 to pi/2 (clockwise on screen, y down), closed back to the centre. One subpath
        // holding the centre, so the fill contains a point near the centre inside the wedge and none outside it.
        let p = try play(#"[["beginPath"],["moveTo",50,50],["arc",50,50,40,0,1.5707963,false],["closePath"]]"#)
        var moves = 0
        p.path.forEach { if case .move = $0 { moves += 1 } }
        #expect(moves == 1)
        #expect(p.path.contains(CGPoint(x: 55, y: 55)))
        #expect(!p.path.contains(CGPoint(x: 45, y: 55)))
        #expect(!p.path.contains(CGPoint(x: 55, y: 45)))
    }

    @Test func aRingSectorIsOneFilledShape() throws {
        // Outer arc clockwise, inner arc back counter-clockwise, closed: the band between them fills, the hole does not.
        let p = try play(#"[["beginPath"],["arc",50,50,40,0,3.14159,false],["arc",50,50,20,3.14159,0,true],["closePath"]]"#)
        #expect(p.path.contains(CGPoint(x: 50, y: 80)))
        #expect(!p.path.contains(CGPoint(x: 50, y: 60)))
        #expect(!p.path.contains(CGPoint(x: 50, y: 30)))
    }

    @Test func restoreUndoesTheTransform() throws {
        let p = try play(#"[["save"],["translate",10,20],["restore"],["beginPath"],["rect",0,0,5,5]]"#)
        #expect(p.path.boundingRect == CGRect(x: 0, y: 0, width: 5, height: 5))
    }

    @Test func fillsAndStrokesArePaints() throws {
        let p = try play(#"[["beginPath"],["rect",0,0,5,5],["fill"],["stroke"],["stroke"]]"#)
        var fills = 0, strokes = 0
        for paint in p.paints {
            switch paint {
            case .fill: fills += 1
            case .stroke: strokes += 1
            default: break
            }
        }
        #expect(fills == 1)
        #expect(strokes == 2)
    }

    @Test func strokeWidthScalesWithTheTransform() throws {
        let p = try play(#"[["set","lineWidth",3],["scale",2,2],["beginPath"],["moveTo",0,0],["lineTo",5,0],["stroke"]]"#)
        guard case let .stroke(_, _, width)? = p.paints.first else { Issue.record("no stroke"); return }
        #expect(abs(width - 6) < 1e-9)
    }

    @Test func drawImageNeedsHeldBytesOfTheRightSize() throws {
        let (pixel, held) = CanvasImages.put(Data([255, 0, 0, 255]))
        let good = try play(#"[["drawImage",{"image":"\#(pixel)"},1,1,2,3,4,5]]"#)
        guard case let .image(_, rect, _, _)? = good.paints.first else { Issue.record("no image paint"); return }
        #expect(rect == CGRect(x: 2, y: 3, width: 4, height: 5))
        let (wrong, short) = CanvasImages.put(Data([255, 0, 0]))
        #expect(try play(#"[["drawImage",{"image":"\#(wrong)"},1,1,0,0,1,1]]"#).paints.isEmpty)
        #expect(try play(#"[["drawImage",{"image":"\#(CanvasImages.key(of: Data([9])))"},1,1,0,0,1,1]]"#).paints.isEmpty, "bytes nothing holds")
        withExtendedLifetime((held, short)) {}
    }
}

@MainActor @Suite struct CanvasPluginPaneTests {
    static let sizeScript = """
    return {
        init = function(p) return p or { got = false } end,
        update = function(state, msg) state.got = true end,
        view = function(state, data)
            return ui.Canvas{ key = 'c', draw = function(ctx, w, h) ctx:fillText(tostring(w), 0, 10) end }
        end,
    }
    """

    static let pointerScript = """
    return {
        init = function(p) return p or { log = {} } end,
        update = function(state, msg)
            table.insert(state.log, msg.type .. ' ' .. tostring(msg.kind) .. ' ' .. tostring(msg.x) .. ' ' .. tostring(msg.y))
        end,
        view = function(state, data)
            return ui.Canvas{ key = 'p', on_pointer = { type = 'pointer' }, draw = function(ctx, w, h) ctx:rect(0, 0, w, h) end }
        end,
    }
    """

    func canvas(_ pane: PluginPane) throws -> ViewNode {
        try #require(pane.tree.all.first { $0.component == "Canvas" })
    }

    func fillTexts(_ pane: PluginPane) throws -> [String] {
        (try canvas(pane).props["commands"]?.arrayValue ?? []).compactMap { c in
            guard let a = c.arrayValue, a.first?.stringValue == "fillText" else { return nil }
            return a[1].stringValue
        }
    }

    @Test func aSizeReportRedrawsWithoutReachingUpdate() throws {
        let pane = PluginPane()
        pane.load(source: Self.sizeScript, chunk: "size.luau")
        #expect(pane.error == nil)
        #expect(try fillTexts(pane) == ["0"])
        let node = try canvas(pane)
        _ = node
        pane.tree.onCanvasSize?("c", 300, 240)
        #expect(try fillTexts(pane) == ["300"])
        #expect(pane.stateJSON == #"{"got":false}"#)
    }

    @Test func aPointerActionReachesUpdateWithTheEventsFields() throws {
        let pane = PluginPane()
        pane.load(source: Self.pointerScript, chunk: "pointer.luau")
        #expect(pane.error == nil)
        let node = try canvas(pane)
        #expect(node.props["pointerAction"] != nil)
        #expect(pane.raise(component: node.id, key: "pointerAction",
                           context: ["kind": "down", "x": 3, "y": 4, "button": 0, "dx": 0, "dy": 0]))
        #expect(pane.stateJSON == #"{"log":["pointer down 3 4"]}"#)
    }
}

@Suite struct CanvasPointerCoalescingTests {
    private struct Sender {
        let c: CanvasPointerCoalescer, into: CanvasPointerCoalescer.Deliver
        init(_ c: CanvasPointerCoalescer, _ into: @escaping CanvasPointerCoalescer.Deliver) { self.c = c; self.into = into }
        func send(_ k: String, _ p: CGPoint, dx: Double, dy: Double) { c.send(CanvasPointerEvent(kind: k, point: p, dx: dx, dy: dy), deliver: into) }
    }
    private struct Event: Equatable { var kind: String; var x: Double; var y: Double; var dx: Double; var dy: Double }

    private func make() -> (Sender, () -> [Event], () -> Void, () -> Int) {
        let c = CanvasPointerCoalescer()
        var got: [Event] = []
        let into: CanvasPointerCoalescer.Deliver = { e in got.append(Event(kind: e.kind, x: e.point.x, y: e.point.y, dx: e.dx, dy: e.dy)) }
        var frames: [() -> Void] = []
        c.schedule = { frames.append($0) }
        return (Sender(c, into), { got }, { let f = frames; frames = []; f.forEach { $0() } }, { frames.count })
    }

    @Test func manyMovesInAFrameSendOneWithTheLatestPosition() {
        let (c, got, frame, scheduled) = make()
        for i in 1...100 { c.send("move", CGPoint(x: Double(i), y: 2), dx: 0, dy: 0) }
        #expect(got().isEmpty)
        #expect(scheduled() == 1)
        frame()
        #expect(got() == [Event(kind: "move", x: 100, y: 2, dx: 0, dy: 0)])
    }

    @Test func dragStepsSumTheirDeltas() {
        let (c, got, frame, _) = make()
        c.send("drag", CGPoint(x: 1, y: 1), dx: 1, dy: 2)
        c.send("drag", CGPoint(x: 4, y: 0), dx: 3, dy: -1)
        frame()
        #expect(got() == [Event(kind: "drag", x: 4, y: 0, dx: 4, dy: 1)])
    }

    @Test func upSendsTheWaitingDragFirstAndNextFrameStartsFresh() {
        let (c, got, frame, _) = make()
        c.send("down", CGPoint(x: 0, y: 0), dx: 0, dy: 0)
        c.send("drag", CGPoint(x: 5, y: 5), dx: 5, dy: 5)
        c.send("up", CGPoint(x: 5, y: 5), dx: 0, dy: 0)
        #expect(got().map(\.kind) == ["down", "drag", "up"])
        frame()
        #expect(got().count == 3)
        c.send("move", CGPoint(x: 9, y: 9), dx: 0, dy: 0)
        frame()
        #expect(got().last == Event(kind: "move", x: 9, y: 9, dx: 0, dy: 0))
    }
}

@Suite struct CanvasTouchesTests {
    private func pt(_ x: Double, _ y: Double) -> CGPoint { CGPoint(x: x, y: y) }

    @Test func oneFingerIsDownDragUp() {
        var t = CanvasTouches()
        #expect(t.began(1, pt(10, 10)) == [CanvasPointerEvent(kind: "down", point: pt(10, 10))])
        #expect(t.moved(1, pt(14, 7)) == [CanvasPointerEvent(kind: "drag", point: pt(14, 7), dx: 4, dy: -3)])
        #expect(t.moved(1, pt(14, 7)).isEmpty)
        #expect(t.ended(1, pt(14, 7)) == [CanvasPointerEvent(kind: "up", point: pt(14, 7))])
        #expect(t.isEmpty && !t.active)
    }

    @Test func aSecondFingerCancelsThePressAndPansByTheMiddle() {
        var t = CanvasTouches()
        _ = t.began(1, pt(100, 100))
        #expect(t.began(2, pt(200, 100)) == [
            CanvasPointerEvent(kind: "up", point: pt(100, 100), cancelled: true),
            CanvasPointerEvent(kind: "magnify", point: pt(150, 100), magnification: 1, phase: "began"),
        ])
        // Both fingers go down 20: the middle moves 10 with each, and they stay as far apart.
        #expect(t.moved(1, pt(100, 120)).filter { $0.kind == "wheel" } == [CanvasPointerEvent(kind: "wheel", point: pt(150, 110), dx: 0, dy: 10)])
        let second = t.moved(2, pt(200, 120))
        #expect(second.first == CanvasPointerEvent(kind: "wheel", point: pt(150, 120), dx: 0, dy: 10))
        #expect(second.last == CanvasPointerEvent(kind: "magnify", point: pt(150, 120), magnification: 1, phase: "changed"))
    }

    @Test func aPinchReportsTheScaleSinceItBeganAtTheMiddle() {
        var t = CanvasTouches()
        _ = t.began(1, pt(100, 100))
        _ = t.began(2, pt(200, 100))
        _ = t.moved(1, pt(50, 100))
        let out = t.moved(2, pt(250, 100))
        #expect(out.last == CanvasPointerEvent(kind: "magnify", point: pt(150, 100), magnification: 2, phase: "changed"))
        #expect(t.ended(2, pt(250, 100)) == [CanvasPointerEvent(kind: "magnify", point: pt(150, 100), magnification: 2, phase: "ended")])
    }

    @Test func aFingerLeftBehindSendsNothingUntilEveryFingerLifts() {
        var t = CanvasTouches()
        _ = t.began(1, pt(0, 0))
        _ = t.began(2, pt(100, 0))
        _ = t.ended(2, pt(100, 0))
        #expect(t.moved(1, pt(30, 30)).isEmpty)
        #expect(t.began(3, pt(5, 5)).isEmpty)
        #expect(t.ended(1, pt(30, 30)).isEmpty)
        #expect(t.began(4, pt(9, 9)) == [CanvasPointerEvent(kind: "down", point: pt(9, 9))])
    }

    @Test func aThirdFingerIsIgnored() {
        var t = CanvasTouches()
        _ = t.began(1, pt(0, 0))
        _ = t.began(2, pt(100, 0))
        #expect(t.began(3, pt(50, 50)).isEmpty)
        #expect(t.moved(3, pt(60, 60)).isEmpty)
        #expect(t.ended(3, pt(60, 60)).isEmpty)
        #expect(t.active)
    }

    @Test func aCancelledPressSendsACancelledUpAndTheNextTouchIsADown() {
        var t = CanvasTouches()
        _ = t.began(1, pt(10, 10))
        _ = t.moved(1, pt(20, 10))
        #expect(t.cancelled() == [CanvasPointerEvent(kind: "up", point: pt(20, 10), cancelled: true)])
        #expect(t.cancelled().isEmpty)
        #expect(t.began(2, pt(1, 1)) == [CanvasPointerEvent(kind: "down", point: pt(1, 1))])
    }
}

@Suite struct CanvasPlayerCacheTests {
    @Test func anEqualListIsParsedOnce() throws {
        let list = try JSONDecoder().decode([JSONValue].self, from: Data(#"[["beginPath"],["rect",1,2,3,4],["fill"]]"#.utf8))
        let cache = CanvasPlayerCache()
        let a = cache.player(for: list, fg: .red)
        _ = cache.player(for: list, fg: .red)
        #expect(cache.builds == 1)
        #expect(a.paints.count == 1)
        let other = try JSONDecoder().decode([JSONValue].self, from: Data(#"[["fill"]]"#.utf8))
        _ = cache.player(for: other, fg: .red)
        #expect(cache.builds == 2)
    }
}
