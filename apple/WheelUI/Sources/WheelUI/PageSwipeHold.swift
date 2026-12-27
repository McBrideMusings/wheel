import SwiftUI

#if os(iOS)
import UIKit
import WebKit

/// A drag that starts where this covers stays there: the pane pager, the one paging scroll view
/// around it, waits for this recogniser, which never fails such a touch. It cancels no touches,
/// prevents nothing and leaves vertical scroll views alone.
///
/// On a web view (`PageSwipeHold(page:)`) it decides per touch instead: the page keeps a sideways
/// drag only where the touched spot uses it (`PageSwipeScript`), else it fails and the pager has it.
///
/// A UIKit view (a web view, a video) takes one of its own. A SwiftUI view cannot: SwiftUI gives a
/// recogniser added outside the view's own gesture no touches. It marks its area instead
/// (`holdsPageSwipes`), which the pager's one recogniser (`overMarkedViews`) reads.
public final class PageSwipeHold: UIGestureRecognizer {
    private var covers: (CGPoint) -> Bool = { _ in true }

    /// The web view this asks about each touch; nil holds every touch `covers`.
    private weak var web: WKWebView?
    private var origin = CGPoint.zero
    private var begun: TimeInterval = 0
    /// A finger that rested this long before it moved is selecting or dragging something on the page.
    private static let restedFor: TimeInterval = 0.5
    /// The sides the page's own scroll view can still pan to, read as the touch starts.
    private var root = Sides()
    /// Which way the drag goes, once it has gone far enough to tell; nil until then.
    private var movingLeft: Bool?
    /// What the page has said it uses: the touched frame, and each frame above it for the elements around that one.
    private var page = Sides()
    /// How many frames are above the touched one; nil until the touched one has answered.
    private var depth: Int?
    private var framesHeard = 0
    private var moved = false
    private var prevented = false
    private var deadline: Timer?
    /// A page that has not answered this long after its drag turned sideways cannot use the drag either.
    private static let patience: TimeInterval = 0.15
    /// Short of the pager's own threshold, so the answer is in hand as the pager asks.
    private static let slop: CGFloat = 6
    /// How far the page's clock for a touch may run from UIKit's: under the time between two touches.
    private static let clockSlack: TimeInterval = 0.05

    /// Which directions of the finger something keeps.
    private struct Sides {
        var left = false
        var right = false
    }

    public init() {
        super.init(target: nil, action: nil)
        cancelsTouchesInView = false
        delaysTouchesBegan = false
        delaysTouchesEnded = false
    }

    /// What answers for the page. A view that empties its content controller's scripts adds this back.
    public static var userScript: WKUserScript {
        WKUserScript(source: PageSwipeScript.script, injectionTime: .atDocumentStart, forMainFrameOnly: false, in: .defaultClient)
    }

    /// Holds `web`'s drags where the page under the finger uses them.
    public convenience init(page web: WKWebView) {
        self.init()
        self.web = web
        let controller = web.configuration.userContentController
        controller.addUserScript(Self.userScript)
        controller.add(Answers(self), contentWorld: .defaultClient, name: PageSwipeScript.handlerName)
    }

    /// The pager's own: it holds only a touch that lands on a view marked `holdsPageSwipes`.
    public static func overMarkedViews() -> PageSwipeHold {
        let hold = PageSwipeHold()
        hold.covers = { point in PageSwipeArea.all.allObjects.contains { $0.covers(point) } }
        return hold
    }

    public override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        guard state == .possible, let touch = touches.first else { return }
        guard let web else {
            state = covers(touch.location(in: nil)) ? .began : .failed
            return
        }
        // A second finger pinches the page.
        if (event.touches(for: self)?.count ?? 1) > 1 {
            state = .began
            return
        }
        origin = touch.location(in: nil)
        begun = touch.timestamp
        // An answer for the touch before may have come in since it ended.
        page = Sides()
        depth = nil
        framesHeard = 0
        moved = false
        prevented = false
        let scroll = web.scrollView
        let inset = scroll.adjustedContentInset
        root = Sides(left: scroll.contentOffset.x < scroll.contentSize.width + inset.right - scroll.bounds.width - 1,
                     right: scroll.contentOffset.x > 1 - inset.left)
    }

    public override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
        if state == .began || state == .changed {
            state = .changed
            return
        }
        guard web != nil, state == .possible, movingLeft == nil, let touch = touches.first else { return }
        let point = touch.location(in: nil)
        let across = point.x - origin.x, down = point.y - origin.y
        guard max(abs(across), abs(down)) >= Self.slop else { return }
        // Up and down was never the pager's, nor a drag that follows a long press.
        guard abs(across) > abs(down), touch.timestamp - begun < Self.restedFor else {
            state = .began
            return
        }
        movingLeft = across < 0
        // Now, not once the page answers: such a row's own pan begins within a few points.
        if let web { letGo(in: web, movingLeft: across < 0) }
        deadline = Timer.scheduledTimer(withTimeInterval: Self.patience, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.decide(late: true) }
        }
        decide()
    }

    public override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
        guard event.touches(for: self)?.allSatisfy({ $0.phase == .ended || $0.phase == .cancelled }) ?? true else { return }
        if state == .began || state == .changed {
            state = .ended
        } else if state == .possible, movingLeft == nil {
            // A tap. A flick the page has not answered yet waits for the answer or the deadline.
            state = .failed
        }
    }

    public override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) { state = .cancelled }

    public override func reset() {
        deadline?.invalidate()
        deadline = nil
        movingLeft = nil
    }

    private func heard(_ body: Any) {
        guard state == .possible, let answer = body as? [String: Any], let age = answer["age"] as? Double else { return }
        // An answer about a touch older than this one is a late one for a touch before it.
        guard age / 1000 < ProcessInfo.processInfo.systemUptime - begun + Self.clockSlack else { return }
        if answer["prevented"] as? Bool == true { prevented = true }
        if answer["left"] as? Bool == true { page.left = true }
        if answer["right"] as? Bool == true { page.right = true }
        switch answer["phase"] as? String {
        case "start": depth = answer["depth"] as? Int ?? 0
        case "frame": framesHeard += 1
        default: moved = true
        }
        decide()
    }

    /// Keeps the drag (`began`) or gives it to the pager (`failed`), once enough is known.
    private func decide(late: Bool = false) {
        guard state == .possible, let left = movingLeft else { return }
        let keeps = prevented || (left ? root.left || page.left : root.right || page.right)
        if keeps {
            state = .began
        } else if late || (moved && depth.map({ framesHeard >= $0 }) == true) {
            state = .failed
        }
    }

    /// WebKit gives a row that scrolls sideways a scroll view of its own, which at its end would
    /// still take the drag to rubber-band: end its part in this touch.
    private func letGo(in view: UIView, movingLeft: Bool) {
        for child in view.subviews { letGo(in: child, movingLeft: movingLeft) }
        guard let scroll = view as? UIScrollView, scroll !== web?.scrollView,
              scroll.contentSize.width > scroll.bounds.width + 1,
              scroll.bounds.contains(scroll.convert(origin, from: nil)),
              movingLeft ? scroll.contentOffset.x >= scroll.contentSize.width - scroll.bounds.width - 1 : scroll.contentOffset.x <= 1
        else { return }
        scroll.panGestureRecognizer.isEnabled = false
        scroll.panGestureRecognizer.isEnabled = true
    }

    /// The content controller keeps its handlers, so this one holds the recogniser weakly.
    private final class Answers: NSObject, WKScriptMessageHandler {
        private weak var hold: PageSwipeHold?
        init(_ hold: PageSwipeHold) { self.hold = hold }
        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            hold?.heard(message.body)
        }
    }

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
