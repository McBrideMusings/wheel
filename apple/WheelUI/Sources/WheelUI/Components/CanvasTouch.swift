import CoreGraphics
import Foundation
import WheelKit

/// One pointer event a drawn Canvas raises: `kind` is `move`, `down`, `drag`, `up`, `wheel` or `magnify`.
struct CanvasPointerEvent: Equatable {
    var kind: String
    var point: CGPoint
    var dx: Double = 0
    var dy: Double = 0
    /// `magnify` only: the scale since the pinch began, 1 at its start.
    var magnification: Double?
    /// `magnify` only: `began`, `changed` or `ended`.
    var phase: String?
    /// The keys held (a hardware keyboard's): `command`, `shift`, `option` or `control`.
    var modifiers: [String] = []
    /// On a `down`: 1 for a press, 2 for a second tap close behind the first, and so on.
    var clicks = 1
    /// An `up` whose press was taken away (a second finger landed, the system cancelled the touch, the Canvas left the page).
    var cancelled = false

    /// What the script's `update` gets: the place and movement, `button` 0 (a finger is the left button), `modifiers` (the keys a hardware
    /// keyboard holds), and on a `down` `clicks` (taps in a row, each within `CanvasTouches.tapWindow` seconds and `tapRadius` points of the last).
    var fields: [String: JSONValue] {
        var f: [String: JSONValue] = ["kind": .string(kind), "x": .number(point.x), "y": .number(point.y), "button": .number(0),
                                      "dx": .number(dx), "dy": .number(dy), "modifiers": .array(modifiers.map { .string($0) })]
        if kind == "down" { f["clicks"] = .number(Double(clicks)) }
        if let magnification { f["magnification"] = .number(magnification) }
        if let phase { f["phase"] = .string(phase) }
        if cancelled { f["cancelled"] = .bool(true) }
        return f
    }
}

/// Turns the fingers on a drawn Canvas into its pointer events. One finger is a press: `down`, `drag`, `up`. A second
/// finger ends the press with a cancelled `up` and starts a two-finger gesture: each move sends `wheel` (how far the
/// middle of the two moved) and `magnify` (how far apart they are against the start). After that nothing is sent until
/// every finger has lifted, so a finger left behind never jumps into a drag.
struct CanvasTouches {
    private enum Mode { case idle, press, pair, spent }
    private var mode = Mode.idle
    private var points: [(id: Int, at: CGPoint)] = []
    private var span = 0.0
    private var scale = 1.0
    /// The last press that ended as a tap (it moved under `tapRadius`): when and where, and how many taps in a row it made.
    private var lastTap: (time: TimeInterval, at: CGPoint, clicks: Int)?
    private var travelled = 0.0
    private var pressClicks = 1
    static let tapWindow: TimeInterval = 0.35
    static let tapRadius = 24.0

    private var middle: CGPoint { CGPoint(x: (points[0].at.x + points[1].at.x) / 2, y: (points[0].at.y + points[1].at.y) / 2) }
    private var apart: Double { hypot(points[0].at.x - points[1].at.x, points[0].at.y - points[1].at.y) }

    /// No finger the Canvas follows is down.
    var isEmpty: Bool { points.isEmpty }

    /// Whether a press or a two-finger gesture is under way.
    var active: Bool { mode == .press || mode == .pair }

    mutating func began(_ id: Int, _ p: CGPoint, at time: TimeInterval = ProcessInfo.processInfo.systemUptime) -> [CanvasPointerEvent] {
        switch mode {
        case .idle:
            points = [(id, p)]
            mode = .press
            travelled = 0
            var clicks = 1
            if let last = lastTap, time - last.time <= Self.tapWindow, hypot(p.x - last.at.x, p.y - last.at.y) <= Self.tapRadius { clicks = last.clicks + 1 }
            pressClicks = clicks
            return [CanvasPointerEvent(kind: "down", point: p, clicks: clicks)]
        case .press:
            let first = points[0].at
            points.append((id, p))
            mode = .pair
            span = max(apart, 1)
            scale = 1
            return [CanvasPointerEvent(kind: "up", point: first, cancelled: true),
                    CanvasPointerEvent(kind: "magnify", point: middle, magnification: 1, phase: "began")]
        case .pair, .spent:
            return []
        }
    }

    mutating func moved(_ id: Int, _ p: CGPoint) -> [CanvasPointerEvent] {
        guard let i = points.firstIndex(where: { $0.id == id }), points[i].at != p else { return [] }
        switch mode {
        case .press:
            let from = points[i].at
            points[i].at = p
            travelled += hypot(p.x - from.x, p.y - from.y)
            return [CanvasPointerEvent(kind: "drag", point: p, dx: p.x - from.x, dy: p.y - from.y)]
        case .pair:
            let from = middle
            points[i].at = p
            let to = middle
            var out: [CanvasPointerEvent] = []
            if to != from { out.append(CanvasPointerEvent(kind: "wheel", point: to, dx: to.x - from.x, dy: to.y - from.y)) }
            let now = apart / span
            if now != scale {
                scale = now
                out.append(CanvasPointerEvent(kind: "magnify", point: to, magnification: now, phase: "changed"))
            }
            return out
        case .idle, .spent:
            return []
        }
    }

    mutating func ended(_ id: Int, _ p: CGPoint, at time: TimeInterval = ProcessInfo.processInfo.systemUptime) -> [CanvasPointerEvent] {
        guard let i = points.firstIndex(where: { $0.id == id }) else { return [] }
        var out: [CanvasPointerEvent] = []
        switch mode {
        case .press:
            out = [CanvasPointerEvent(kind: "up", point: p)]
            lastTap = travelled <= Self.tapRadius ? (time, p, pressClicks) : nil
        case .pair:
            out = [CanvasPointerEvent(kind: "magnify", point: middle, magnification: scale, phase: "ended")]
            lastTap = nil
        case .idle, .spent:
            break
        }
        points.remove(at: i)
        mode = points.isEmpty ? .idle : .spent
        return out
    }

    /// The system took every touch away, or the Canvas left the page.
    mutating func cancelled() -> [CanvasPointerEvent] {
        var out: [CanvasPointerEvent] = []
        switch mode {
        case .press:
            out = [CanvasPointerEvent(kind: "up", point: points[0].at, cancelled: true)]
        case .pair:
            out = [CanvasPointerEvent(kind: "magnify", point: middle, magnification: scale, phase: "ended")]
        case .idle, .spent:
            break
        }
        points = []
        mode = .idle
        return out
    }
}
