import SwiftUI

#if os(iOS)
import UIKit

/// A drag that starts where this covers stays there: the pane pager, the one paging scroll view
/// around it, waits for this recogniser, which never fails such a touch. It cancels no touches,
/// prevents nothing and leaves vertical scroll views alone.
///
/// A UIKit view (a web view, a video) takes one of its own. A SwiftUI view cannot: SwiftUI gives a
/// recogniser added outside the view's own gesture no touches. It marks its area instead
/// (`holdsPageSwipes`), which the pager's one recogniser (`overMarkedViews`) reads.
public final class PageSwipeHold: UIGestureRecognizer {
    private var covers: (CGPoint) -> Bool = { _ in true }

    public init() {
        super.init(target: nil, action: nil)
        cancelsTouchesInView = false
        delaysTouchesBegan = false
        delaysTouchesEnded = false
    }

    /// The pager's own: it holds only a touch that lands on a view marked `holdsPageSwipes`.
    public static func overMarkedViews() -> PageSwipeHold {
        let hold = PageSwipeHold()
        hold.covers = { point in PageSwipeArea.all.allObjects.contains { $0.covers(point) } }
        return hold
    }

    public override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        guard state == .possible, let touch = touches.first else { return }
        state = covers(touch.location(in: nil)) ? .began : .failed
    }

    public override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
        if state == .began || state == .changed { state = .changed }
    }

    public override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
        if event.touches(for: self)?.allSatisfy({ $0.phase == .ended || $0.phase == .cancelled }) ?? true { state = .ended }
    }

    public override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) { state = .cancelled }

    public override func canPrevent(_ other: UIGestureRecognizer) -> Bool { false }
    public override func canBePrevented(by other: UIGestureRecognizer) -> Bool { false }
    public override func shouldBeRequiredToFail(by other: UIGestureRecognizer) -> Bool {
        (other.view as? UIScrollView)?.isPagingEnabled == true
    }
}

/// The invisible view behind a SwiftUI view that holds its drags: where it is, is where they start.
private final class PageSwipeArea: UIView {
    static let all = NSHashTable<PageSwipeArea>.weakObjects()

    /// Whether `point`, in the window, is on a part of this a person can see: inside itself and
    /// inside every scroll view around it, so a part scrolled under a header holds nothing.
    func covers(_ point: CGPoint) -> Bool {
        guard window != nil, convert(bounds, to: nil).contains(point) else { return false }
        var view = superview
        while let next = view {
            if next is UIScrollView, !next.convert(next.bounds, to: nil).contains(point) { return false }
            view = next.superview
        }
        return true
    }
}

private struct PageSwipeAreaView: UIViewRepresentable {
    func makeUIView(context: Context) -> PageSwipeArea {
        let area = PageSwipeArea()
        area.isUserInteractionEnabled = false
        PageSwipeArea.all.add(area)
        return area
    }

    func updateUIView(_ view: PageSwipeArea, context: Context) {}
}
#endif

extension View {
    /// Sideways drags that start on this view are its own: the phone's pane pager does not take them.
    @ViewBuilder public func holdsPageSwipes() -> some View {
        #if os(iOS)
        background(PageSwipeAreaView())
        #else
        self
        #endif
    }
}
