import CoreGraphics

/// The phone's swipe from a space's first page back to home.
public enum HomeSwipe {
    /// A rightward flick this fast goes home however far it went; a leftward one this fast stays.
    static let flick: CGFloat = 500

    /// Whether a space let go `translation` points to the right, moving at `velocity` points a
    /// second, goes on to home rather than back.
    public static func goesHome(translation: CGFloat, velocity: CGFloat, width: CGFloat) -> Bool {
        guard translation > 0, velocity > -flick else { return false }
        return velocity > flick || translation > width / 3
    }
}
