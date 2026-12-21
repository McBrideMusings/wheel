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
    /// An `up` whose press was taken away (a second finger landed, the system cancelled the touch, the Canvas left the page).
    var cancelled = false

    /// What the script's `update` gets: the place and movement, `button` 0 (a finger is the left button), `modifiers` empty (a finger holds no key),
    /// and on a `down` `clicks` 1 (the touch machine reports no double tap).
    var fields: [String: JSONValue] {
        var f: [String: JSONValue] = ["kind": .string(kind), "x": .number(point.x), "y": .number(point.y), "button": .number(0),
                                      "dx": .number(dx), "dy": .number(dy), "modifiers": .array([])]
        if kind == "down" { f["clicks"] = .number(1) }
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

    private var middle: CGPoint { CGPoint(x: (points[0].at.x + points[1].at.x) / 2, y: (points[0].at.y + points[1].at.y) / 2) }
    private var apart: Double { hypot(points[0].at.x - points[1].at.x, points[0].at.y - points[1].at.y) }

    /// No finger the Canvas follows is down.
    var isEmpty: Bool { points.isEmpty }

    /// Whether a press or a two-finger gesture is under way.
    var active: Bool { mode == .press || mode == .pair }

    mutating func began(_ id: Int, _ p: CGPoint) -> [CanvasPointerEvent] {
        switch mode {
        case .idle:
            points = [(id, p)]
            mode = .press
            return [CanvasPointerEvent(kind: "down", point: p)]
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

    mutating func ended(_ id: Int, _ p: CGPoint) -> [CanvasPointerEvent] {
        guard let i = points.firstIndex(where: { $0.id == id }) else { return [] }
        var out: [CanvasPointerEvent] = []
        switch mode {
        case .press:
            out = [CanvasPointerEvent(kind: "up", point: p)]
        case .pair:
            out = [CanvasPointerEvent(kind: "magnify", point: middle, magnification: scale, phase: "ended")]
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
