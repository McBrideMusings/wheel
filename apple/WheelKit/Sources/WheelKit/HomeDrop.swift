/// Where a space dragged on the phone's home lands among a session's spaces.
public enum HomeDrop: Equatable, Sendable {
    case before(String)
    case after(String)
    case end

    /// The `index` `session_move` takes: wheeld takes the space out first, so it counts the others only.
    /// Nil where dropping `space` into `held` changes nothing.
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
