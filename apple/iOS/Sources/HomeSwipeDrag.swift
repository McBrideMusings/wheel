import SwiftUI
import UIKit
import WheelKit
import WheelUI

/// A space's first page dragged to the right takes the whole space with it, off home, which lies
/// under it. The pane pager's own drag drives it, so whatever keeps a drag from the pager (a pane
/// that holds it, a sideways scroller, something drawn over the pages) keeps it from this too.
@MainActor final class HomeSwipeDrag: NSObject {
    /// Whether the page on screen is the one a swipe right leaves the space from.
    var atFirstPage: () -> Bool = { false }
    /// How far right the space is drawn.
    var moved: (CGFloat) -> Void = { _ in }
    var goHome: () -> Void = {}

    private weak var pager: UIScrollView?
    /// Nil until the drag's direction is read.
    private var taken: Bool?
    /// The pager's offset at the start, which a taken drag holds it at.
    private var rest: CGFloat = 0

    func attach(_ scroll: UIScrollView) {
        guard pager !== scroll else { return }
        pager?.panGestureRecognizer.removeTarget(self, action: #selector(panned(_:)))
        pager = scroll
        // A space of one page still drags.
        scroll.alwaysBounceHorizontal = true
        scroll.addGestureRecognizer(PageSwipeHold.overMarkedViews())
        scroll.panGestureRecognizer.addTarget(self, action: #selector(panned(_:)))
        Log.info("home swipe: on \(type(of: scroll)), offset \(Int(scroll.contentOffset.x)) of \(Int(scroll.contentSize.width))")
    }

    @objc private func panned(_ pan: UIPanGestureRecognizer) {
        guard let pager else { return }
        let window = pager.window
        switch pan.state {
        case .began:
            taken = atFirstPage() ? nil : false
            rest = pager.contentOffset.x
            read(pan.translation(in: window), velocity: pan.velocity(in: window))
        case .changed:
            read(pan.translation(in: window), velocity: pan.velocity(in: window))
        case .ended, .cancelled, .failed:
            guard taken == true else { return }
            taken = nil
            pager.setContentOffset(CGPoint(x: rest, y: pager.contentOffset.y), animated: false)
            end(translation: pan.translation(in: window).x, velocity: pan.state == .ended ? pan.velocity(in: window).x : 0,
                width: pager.bounds.width, cancelled: pan.state != .ended)
        default:
            break
        }
    }

    private func read(_ translation: CGPoint, velocity: CGPoint) {
        if taken == nil {
            let way = translation == .zero ? velocity : translation
            guard way != .zero else { return }
            taken = way.x > abs(way.y)
        }
        guard taken == true else { return }
        pager?.contentOffset.x = rest
        moved(max(0, translation.x))
    }

    func end(translation: CGFloat, velocity: CGFloat, width: CGFloat, cancelled: Bool = false) {
        if !cancelled, HomeSwipe.goesHome(translation: translation, velocity: velocity, width: width) {
            Log.info("home swipe: home at \(Int(translation)) pt, \(Int(velocity)) pt/s")
            goHome()
        } else {
            Log.info("home swipe: back at \(Int(translation)) pt, \(Int(velocity)) pt/s")
            withAnimation(PageMotion.arrive) { moved(0) }
        }
    }
}

/// Finds the pager from inside one of its pages.
struct PagerFinder: UIViewRepresentable {
    let found: (UIScrollView) -> Void

    final class Probe: UIView {
        var found: (UIScrollView) -> Void = { _ in }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            guard window != nil else { return }
            DispatchQueue.main.async { [weak self] in
                var view = self?.superview
                while let next = view {
                    if let scroll = next as? UIScrollView, scroll.isPagingEnabled { self?.found(scroll); return }
                    view = next.superview
                }
                Log.info("home swipe: no pager around the page")
            }
        }
    }

    func makeUIView(context: Context) -> Probe {
        let probe = Probe()
        probe.isUserInteractionEnabled = false
        probe.found = found
        return probe
    }

    func updateUIView(_ view: Probe, context: Context) { view.found = found }
}
