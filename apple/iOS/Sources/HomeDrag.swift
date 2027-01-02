import SwiftUI
import UniformTypeIdentifiers
import WheelKit

/// A space row or session heading lifted on home. It lands only on its own machine, whose wheeld made it.
struct HomeDragged: Equatable {
    enum Item: Equatable {
        case space(String)
        case session(String)
    }

    let server: ObjectIdentifier
    let item: Item

    var space: String? { if case let .space(id) = item { id } else { nil } }
    var session: String? { if case let .session(id) = item { id } else { nil } }
}

/// The place under the dragged row, which home marks.
struct HomeAim: Equatable {
    enum Place: Equatable {
        case row(HomeDrop)
        case session
        case newSession
        /// Where a dragged session lands among its machine's sessions.
        case reorder(HomeDrop)
    }

    let server: ObjectIdentifier
    /// Empty for the new session target.
    let session: String
    let place: Place
}

/// Makes a row or heading draggable: a long press lifts it, held still it opens its menu, moved it drags. Only iOS 27
/// tells a view its drag ended, so an older one leaves it where it is and moves through the menu.
struct HomeDragSource: ViewModifier {
    let id: String
    let enabled: Bool
    let began: () -> Void
    let ended: () -> Void

    func body(content: Content) -> some View {
        if #available(iOS 27, *), enabled {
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

/// Where the dragged row is on screen, and the drop target that says so.
struct DragPointer: Equatable {
    let target: UUID
    let y: CGFloat
}

/// A drop target that also tells its page where the dragged row is, so the page can scroll near its edges without a
/// target of its own lying over the rows.
struct HomeDropSite<Delegate: DropDelegate>: ViewModifier {
    @Binding var pointer: DragPointer?
    let delegate: Delegate
    @State private var id = UUID()
    @State private var top: CGFloat = 0

    func body(content: Content) -> some View {
        content
            .onGeometryChange(for: CGFloat.self) { $0.frame(in: .global).minY } action: { top = $0 }
            .onDrop(of: [.utf8PlainText], delegate: Reporting(base: delegate, id: id, top: top, pointer: $pointer))
    }

    private struct Reporting: DropDelegate {
        let base: Delegate
        let id: UUID
        let top: CGFloat
        @Binding var pointer: DragPointer?

        func validateDrop(info: DropInfo) -> Bool { base.validateDrop(info: info) }

        func dropUpdated(info: DropInfo) -> DropProposal? {
            let now = DragPointer(target: id, y: top + info.location.y)
            if pointer != now { pointer = now }
            return base.dropUpdated(info: info)
        }

        func dropExited(info: DropInfo) {
            if pointer?.target == id { pointer = nil }
            base.dropExited(info: info)
        }

        func performDrop(info: DropInfo) -> Bool {
            pointer = nil
            return base.performDrop(info: info)
        }
    }
}

/// The page under the rows and headers: it takes the drag between them, and drops nothing.
struct PageGap: DropDelegate {
    func dropUpdated(info: DropInfo) -> DropProposal? { DropProposal(operation: .move) }
    func performDrop(info: DropInfo) -> Bool { false }
}

/// Scrolls a page while a dragged row rests near its top or foot, which SwiftUI's `ScrollView` does not do by itself.
/// `foot` is the height at the bottom that something else covers.
struct DragScroll: ViewModifier {
    let dragging: Bool
    let foot: CGFloat
    @Binding var pointer: DragPointer?
    @State private var position = ScrollPosition()
    @State private var offset: CGFloat = 0
    @State private var limit: CGFloat = 0
    @State private var frame = CGRect.zero

    private static let zone: CGFloat = 64

    /// -1 while the row rests at the top, 1 at the foot.
    private var direction: CGFloat {
        guard dragging, let y = pointer?.y else { return 0 }
        if y >= frame.minY, y < frame.minY + Self.zone { return -1 }
        let end = frame.maxY - foot
        return y > end - Self.zone && y <= end ? 1 : 0
    }

    func body(content: Content) -> some View {
        content
            .scrollPosition($position)
            .modifier(HomeDropSite(pointer: $pointer, delegate: PageGap()))
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { frame = $0 }
            .onScrollGeometryChange(for: [CGFloat].self) { geometry in
                let top = -geometry.contentInsets.top
                return [geometry.contentOffset.y - top,
                        geometry.contentSize.height + geometry.contentInsets.bottom - geometry.containerSize.height - top]
            } action: { _, now in
                offset = now[0]
                limit = max(0, now[1])
            }
            .task(id: direction) {
                var at = offset
                while direction != 0, !Task.isCancelled {
                    at = min(max(at + direction * 8, 0), limit)
                    position.scrollTo(y: at)
                    try? await Task.sleep(for: .milliseconds(16))
                }
            }
    }
}
