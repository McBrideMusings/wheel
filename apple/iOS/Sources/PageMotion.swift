import SwiftUI

/// DESIGN.md's Motion for the phone's page changes. A page arrives over the one it covers, which
/// stays mounted underneath, and leaves the way it came; Reduce Motion fades instead.
enum PageMotion {
    static let arrive = Animation.timingCurve(0.2, 0, 0, 1, duration: 0.22)
    static let leave = Animation.timingCurve(0.4, 0, 1, 1, duration: 0.22)
    static let fade = Animation.easeInOut(duration: 0.15)
    /// A notice about a page's content, held back so a page that detaches as it leaves never shows it.
    static var lateNotice: AnyTransition { .asymmetric(insertion: .opacity.animation(fade.delay(0.3)), removal: .identity) }
    /// A page another pushes over: it stays until the push ends, then leaves the view tree.
    static var coveredPage: AnyTransition { .asymmetric(insertion: .identity, removal: .opacity.animation(.linear(duration: 0.01).delay(0.22))) }
}

extension View {
    /// This view comes and goes from `edge`, above its siblings in a `ZStack` while it does.
    func pageTransition(_ edge: Edge) -> some View { modifier(PageTransition(edge: edge)) }
}

private struct PageTransition: ViewModifier {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let edge: Edge

    func body(content: Content) -> some View {
        let fade = AnyTransition.opacity.animation(PageMotion.fade)
        content
            // One piece: without it a glass button on the page travels apart from its page.
            .geometryGroup()
            .transition(reduceMotion ? fade : .asymmetric(insertion: .move(edge: edge).animation(PageMotion.arrive),
                                                          removal: .move(edge: edge).animation(PageMotion.leave)))
            // Without it SwiftUI draws a leaving view behind the siblings it should slide off.
            .zIndex(1)
    }
}

/// The log's record of the setting. It sits on a view: the App struct's environment never carries it.
struct ReduceMotionLog: ViewModifier {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        content.onChange(of: reduceMotion, initial: true) { _, on in Log.info("reduce motion \(on ? "on" : "off")") }
    }
}
