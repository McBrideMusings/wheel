/// Reads a person's scroll of a page as "hide the bars" or "show the bars": 30 points of travel one way.
public struct BarScroll {
    public static let travel = 30.0
    private var last: Double?
    private var run = 0.0

    public init() {}

    /// The page is at `offset`, between `top` and `bottom`. True hides the bars, false shows them, nil leaves them.
    public mutating func moved(to offset: Double, top: Double, bottom: Double) -> Bool? {
        // A page that cannot scroll only rubber-bands, which says nothing: its bars are the person's to tuck.
        guard bottom > top else { return nil }
        let y = min(max(offset, top), bottom)
        defer { last = y }
        guard let last, y != last else { return nil }
        if y <= top { return false }
        let step = y - last
        run = (step > 0) == (run > 0) ? run + step : step
        if run >= Self.travel { return true }
        if run <= -Self.travel { return false }
        return nil
    }
}
