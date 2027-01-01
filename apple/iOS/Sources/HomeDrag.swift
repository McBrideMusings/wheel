import SwiftUI
import UniformTypeIdentifiers
import WheelKit

/// A space row lifted on home. It lands only on its own machine: a space belongs to the wheeld that made it.
struct HomeDragged: Equatable {
    let server: ObjectIdentifier
    let space: String
}

/// The place under the dragged row, which home marks.
struct HomeAim: Equatable {
    enum Place: Equatable {
        case row(HomeDrop)
        case session
        case newSession
    }

    let server: ObjectIdentifier
    /// Empty for the new session target.
    let session: String
    let place: Place
}

/// Makes a row draggable: a long press lifts it, held still it opens the row's menu, moved it drags. Only iOS 27 tells
/// a view its drag ended, so an older one leaves the row where it is and moves spaces through the menu.
struct SpaceDragSource: ViewModifier {
    let id: String
    let began: () -> Void
    let ended: () -> Void

    func body(content: Content) -> some View {
        if #available(iOS 27, *) {
            content.draggable(id).onDragSessionUpdated { session in
                switch session.phase {
                case .initial, .active: began()
                case .ended, .dataTransferCompleted: ended()
                @unknown default: break
                }
            }
        } else {
            content
        }
    }
}

/// One drop target on home. `aim` answers where a drop at a point would land, `land` does it.
struct HomeDropTarget: DropDelegate {
    let accepts: () -> Bool
    let aim: (CGPoint) -> HomeAim
    @Binding var aimed: HomeAim?
    let land: (HomeAim) -> Void

    func validateDrop(info: DropInfo) -> Bool { accepts() }

    func dropUpdated(info: DropInfo) -> DropProposal? {
        let now = aim(info.location)
        if aimed != now { aimed = now }
        return DropProposal(operation: .move)
    }

    func dropExited(info: DropInfo) {
        let mine = aim(info.location)
        // The next target's update may land first, and its mark stays.
        if aimed?.server == mine.server, aimed?.session == mine.session { aimed = nil }
    }

    func performDrop(info: DropInfo) -> Bool {
        aimed = nil
        land(aim(info.location))
        return true
    }
}

/// Scrolls a page while a dragged row rests near its top or foot, which SwiftUI's `ScrollView` does not do by itself.
/// `foot` is the height at the bottom that something else covers.
struct DragScroll: ViewModifier {
    let dragging: Bool
    let foot: CGFloat
    @State private var position = ScrollPosition()
    @State private var offset: CGFloat = 0
    @State private var limit: CGFloat = 0
    /// -1 while the row rests at the top, 1 at the foot.
    @State private var direction: CGFloat = 0

    func body(content: Content) -> some View {
        content
            .scrollPosition($position)
            .onScrollGeometryChange(for: [CGFloat].self) { geometry in
                let top = -geometry.contentInsets.top
                return [geometry.contentOffset.y - top,
                        geometry.contentSize.height + geometry.contentInsets.bottom - geometry.containerSize.height - top]
            } action: { _, now in
                offset = now[0]
                limit = max(0, now[1])
            }
            .overlay(alignment: .top) { zone(-1) }
            .overlay(alignment: .bottom) { zone(1).padding(.bottom, foot) }
            .task(id: direction) {
                var at = offset
                while direction != 0, !Task.isCancelled {
                    at = min(max(at + direction * 8, 0), limit)
                    position.scrollTo(y: at)
                    try? await Task.sleep(for: .milliseconds(16))
                }
            }
            .onChange(of: dragging) { if !dragging { direction = 0 } }
    }

    /// Present only during a drag, so it takes no touch otherwise.
    @ViewBuilder private func zone(_ way: CGFloat) -> some View {
        if dragging {
            Color.clear.frame(height: 64).contentShape(Rectangle())
                .onDrop(of: [.utf8PlainText], delegate: EdgeDrop(way: way, direction: $direction))
        }
    }
}

private struct EdgeDrop: DropDelegate {
    let way: CGFloat
    @Binding var direction: CGFloat

    func dropEntered(info: DropInfo) { direction = way }
    func dropExited(info: DropInfo) { direction = 0 }
    func dropUpdated(info: DropInfo) -> DropProposal? { DropProposal(operation: .move) }
    func performDrop(info: DropInfo) -> Bool {
        direction = 0
        return false
    }
}
