#if os(iOS)
import SwiftUI
import UIKit

/// A drag that starts on the view this is on stays with that view: the pane pager, the one paging
/// scroll view around it, waits for this recogniser, which never fails a touch. It cancels no
/// touches, prevents nothing and leaves vertical scroll views alone.
public final class PageSwipeHold: UIGestureRecognizer, UIGestureRecognizerDelegate {
    public init() {
        super.init(target: nil, action: nil)
        cancelsTouchesInView = false
        delaysTouchesBegan = false
        delaysTouchesEnded = false
        delegate = self
    }

    public override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        if state == .possible { state = .began }
    }

    public override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) { state = .changed }

    public override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
        if event.allTouches?.allSatisfy({ $0.phase == .ended || $0.phase == .cancelled }) ?? true { state = .ended }
    }

    public override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) { state = .cancelled }

    public override func canPrevent(_ other: UIGestureRecognizer) -> Bool { false }
    public override func canBePrevented(by other: UIGestureRecognizer) -> Bool { false }
    public override func shouldBeRequiredToFail(by other: UIGestureRecognizer) -> Bool {
        (other.view as? UIScrollView)?.isPagingEnabled == true
    }

    public func gestureRecognizer(_ gesture: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool { true }
}

private struct PageSwipeHoldGesture: UIGestureRecognizerRepresentable {
    let holds: Bool

    func makeUIGestureRecognizer(context: Context) -> PageSwipeHold {
        let hold = PageSwipeHold()
        hold.isEnabled = holds
        return hold
    }

    func updateUIGestureRecognizer(_ hold: PageSwipeHold, context: Context) { hold.isEnabled = holds }
}
#endif

import SwiftUI

extension View {
    /// Sideways drags that start on this view are its own: the phone's pane pager does not take them.
    @ViewBuilder public func holdsPageSwipes(_ holds: Bool = true) -> some View {
        #if os(iOS)
        gesture(PageSwipeHoldGesture(holds: holds))
        #else
        self
        #endif
    }
}
