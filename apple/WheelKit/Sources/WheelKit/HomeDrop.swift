/// Where a space or session dragged on the phone's home lands in the list it joins.
public enum HomeDrop: Equatable, Sendable {
    case before(String)
    case after(String)
    case end

    /// Dragging `moving` onto `target` takes its place: after it from above, before it from below. Nil on itself.
    public static func taking(_ target: String, moving: String, in held: [String]) -> HomeDrop? {
        guard let from = held.firstIndex(of: moving), let to = held.firstIndex(of: target), from != to else { return nil }
        return from < to ? .after(target) : .before(target)
    }

    /// The `index` `session_move` and `session_reorder` take: wheeld takes the moved one out first, so it counts the others only.
    /// Nil where dropping it into `held` changes nothing.
    public func index(moving space: String, into held: [String]) -> Int? {
        let others = held.filter { $0 != space }
        let index: Int
        switch self {
        case let .before(row):
            guard row != space, let at = others.firstIndex(of: row) else { return nil }
            index = at
        case let .after(row):
            guard row != space, let at = others.firstIndex(of: row) else { return nil }
            index = at + 1
        case .end:
            index = others.count
        }
        return held.firstIndex(of: space) == index ? nil : index
    }
}
