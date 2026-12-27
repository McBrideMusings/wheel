import SwiftUI

/// One row of the transcript's list.
enum TranscriptEntry: Hashable, Sendable {
    /// The line above an earlier conversation, and that conversation's items.
    case divider(String), earlier(String, Int)
    case empty
    case item(Int)
}

/// Where a transcript was left while scrolled back: the row at the top and where its top sat in the view.
struct TranscriptPlace: Equatable {
    var entry: TranscriptEntry
    var top: CGFloat
}

#if os(iOS)
import ChatLayout
import UIKit

/// The transcript's rows in a collection view laid out by ChatLayout. Rows are sized as they come on
/// screen, and every correction is made so that what is being read stays where it is.
struct TranscriptList: UIViewRepresentable {
    let chat: AgentChat
    let entries: [TranscriptEntry]
    let endRequest: Int
    let revealCall: String?
    let row: (TranscriptEntry) -> AnyView

    func makeCoordinator() -> TranscriptScroller { TranscriptScroller(chat: chat) }

    func makeUIView(context: Context) -> UICollectionView { context.coordinator.view }

    func updateUIView(_ view: UICollectionView, context: Context) {
        context.coordinator.update(self, environment: context.environment)
    }

    static func dismantleUIView(_ view: UICollectionView, coordinator: TranscriptScroller) {
        coordinator.leave()
    }
}

/// Owns the collection view and keeps its place: at the end while the chat follows it, else on the
/// text at the top of the view.
@MainActor
final class TranscriptScroller: NSObject, UICollectionViewDelegate, ChatLayoutDelegate {
    private var chat: AgentChat
    private let layout = TranscriptLayout()
    let view: TranscriptCollectionView
    private var source: ChatLayoutDiffableDataSource<Int, TranscriptEntry>!
    private var row: (TranscriptEntry) -> AnyView = { _ in AnyView(EmptyView()) }
    private var environment = EnvironmentValues()
    private var entries: [TranscriptEntry] = []
    private var endRequest: Int
    /// The place to go back to, until the view has a size to do it in.
    private var returning: TranscriptPlace?
    /// The rows on screen after the last layout.
    private var shown: Set<TranscriptEntry> = []
    /// A character of the reply that crosses the view's top, and where it was drawn in that reply.
    private var held: (row: Int, offset: Int, y: CGFloat)?

    init(chat: AgentChat) {
        self.chat = chat
        endRequest = chat.endRequest
        view = TranscriptCollectionView(frame: .zero, collectionViewLayout: layout)
        super.init()
        layout.settings.estimatedItemSize = CGSize(width: 390, height: 120)
        layout.keepContentAtBottomOfVisibleArea = true
        layout.supportSelfSizingInvalidation = true
        layout.delegate = self
        // The view and its layout can lay out once more after SwiftUI has let this go.
        layout.shift = { [weak self] in self?.shift(from: $0, to: $1) ?? 0 }
        view.backgroundColor = .clear
        view.alwaysBounceVertical = true
        view.allowsSelection = false
        view.isPrefetchingEnabled = false
        view.selfSizingInvalidation = .enabledIncludingConstraints
        view.delegate = self
        view.laidOut = { [weak self] in self?.settle() }
        let registration = UICollectionView.CellRegistration<TranscriptCell, TranscriptEntry> { [weak self] cell, _, entry in
            self?.fill(cell, with: entry)
        }
        source = ChatLayoutDiffableDataSource(collectionView: view) { view, path, entry in
            view.dequeueConfiguredReusableCell(using: registration, for: path, item: entry)
        }
        enter()
    }

    private var scrolling: Bool { view.isTracking || view.isDragging || view.isDecelerating }
    private var top: CGFloat { view.contentOffset.y + view.adjustedContentInset.top }
    private var endOffset: CGFloat {
        max(-view.adjustedContentInset.top, view.contentSize.height + view.adjustedContentInset.bottom - view.bounds.height)
    }

    private func enter() {
        returning = chat.returnTo
        chat.returnTo = nil
        chat.pinned = returning == nil
    }

    func entry(at path: IndexPath) -> TranscriptEntry? { source.itemIdentifier(for: path) }

    /// The view goes off screen, or to another chat: scrolled back, the chat keeps where it was.
    func leave() {
        chat.returnTo = returning ?? (chat.pinned ? nil : visible().first)
    }

    func update(_ list: TranscriptList, environment: EnvironmentValues) {
        self.environment = environment
        row = list.row
        if list.chat !== chat {
            leave()
            chat = list.chat
            endRequest = chat.endRequest
            entries = []
            shown = []
            held = nil
            enter()
        }
        if list.entries != entries {
            apply(list.entries)
        }
        for cell in view.visibleCells {
            if let cell = cell as? TranscriptCell, let path = view.indexPath(for: cell),
               let entry = source.itemIdentifier(for: path) {
                fill(cell, with: entry)
            }
        }
        if list.endRequest != endRequest {
            endRequest = list.endRequest
            // Later: following the end again publishes, which a view update must not.
            DispatchQueue.main.async { [weak self] in self?.goToEnd() }
        }
        if let call = list.revealCall {
            DispatchQueue.main.async { [weak self] in self?.reveal(call) }
        }
    }

    private func apply(_ new: [TranscriptEntry]) {
        let places = chat.pinned ? [] : visible()
        entries = new
        var snapshot = NSDiffableDataSourceSnapshot<Int, TranscriptEntry>()
        snapshot.appendSections([0])
        snapshot.appendItems(new)
        source.apply(snapshot, animatingDifferences: false) {}
        view.layoutIfNeeded()
        // Rows added or replaced above the view must not move what is on it.
        if let place = places.first(where: { source.indexPath(for: $0.entry) != nil }) {
            go(to: place)
        }
        view.setNeedsLayout()
    }

    private func fill(_ cell: TranscriptCell, with entry: TranscriptEntry) {
        let content = row(entry)
        let environment = environment
        cell.show(entry)
        cell.contentConfiguration = UIHostingConfiguration {
            content
                .environment(\.self, environment)
                .id(entry)
                // A reply lays some of itself out in a second pass (a table), past what a fitting pass
                // sees, so the row reports the height it drew.
                .fixedSize(horizontal: false, vertical: true)
                .onGeometryChange(for: CGFloat.self, of: \.size.height) { [weak cell] in cell?.drew($0, of: entry) }
                .frame(maxHeight: .infinity, alignment: .top)
        }
        .margins(.all, 0)
        .minSize(width: 0, height: 0)
    }

    /// The rows on screen from the top down, each with where its top sits in the view.
    private func visible() -> [TranscriptPlace] {
        view.indexPathsForVisibleItems.sorted().compactMap { path in
            guard let entry = source.itemIdentifier(for: path), let frame = layout.layoutAttributesForItem(at: path)?.frame,
                  frame.maxY > top else { return nil }
            return TranscriptPlace(entry: entry, top: frame.minY - top)
        }
    }

    private func go(to place: TranscriptPlace) {
        guard let path = source.indexPath(for: place.entry), let frame = layout.layoutAttributesForItem(at: path)?.frame else { return }
        let offset = min(endOffset, max(-view.adjustedContentInset.top, frame.minY - place.top - view.adjustedContentInset.top))
        if abs(offset - view.contentOffset.y) > 0.5 { view.contentOffset.y = offset }
    }

    private func goToEnd() {
        if !chat.pinned { UILog.info("transcript \(chat.name): follows the end (the End key)") }
        // Stops a coast, which would carry the view back off the end.
        view.setContentOffset(view.contentOffset, animated: false)
        returning = nil
        chat.pinned = true
        view.setNeedsLayout()
    }

    private func reveal(_ call: String) {
        guard chat.revealCall == call else { return }
        chat.revealCall = nil
        guard let item = chat.item(holdingCall: call), let path = source.indexPath(for: .item(item)) else {
            UILog.info("transcript \(chat.name): no line holds call \(call)")
            return
        }
        UILog.info("transcript \(chat.name): shows call \(call), item \(item)")
        chat.pinned = false
        // Twice: the first scroll measures the rows the second one lands by.
        for _ in 0..<2 {
            view.scrollToItem(at: path, at: .centeredVertically, animated: false)
            view.layoutIfNeeded()
        }
    }

    /// After every layout: go back to the place left, follow the end, or hold the text being read.
    private func settle() {
        guard view.bounds.height > 0, !entries.isEmpty else { return }
        if let place = returning {
            returning = nil
            go(to: place)
        } else if chat.pinned {
            if !scrolling, abs(view.contentOffset.y - endOffset) > 0.5 { view.contentOffset.y = endOffset }
        } else if let held, let drawn = chat.selection.drawn[held.row] {
            // Something inside the reply above the text being read changed height (a picture loaded).
            let moved = drawn.point(of: held.offset).y - held.y
            if abs(moved) > 0.5 { view.contentOffset.y += moved }
        }
        hold()
    }

    private func hold() {
        shown = []
        held = nil
        for path in view.indexPathsForVisibleItems {
            guard let entry = source.itemIdentifier(for: path), let frame = layout.layoutAttributesForItem(at: path)?.frame else { continue }
            shown.insert(entry)
            if case let .item(id) = entry, frame.minY < top, frame.maxY > top, let drawn = chat.selection.drawn[id], !drawn.isEmpty {
                let offset = drawn.offset(at: CGPoint(x: 0, y: top - frame.minY))
                held = (id, offset, drawn.point(of: offset).y)
            }
        }
    }

    /// How far the view moves when the row at `path` goes from `old` to `height` tall.
    private func shift(from old: UICollectionViewLayoutAttributes, to height: CGFloat) -> CGFloat {
        let entry = source.itemIdentifier(for: old.indexPath)
        let first = entry.map { chat.rowHeights[$0] == nil } ?? false
        if let entry { chat.rowHeights[entry] = height }
        let change = height - old.size.height
        // At the end, `settle` follows it.
        guard !chat.pinned || scrolling else { return 0 }
        // A row getting its first height, above rows already whole, moves none of them, wherever the
        // view's top is: a quick scroll brings in several such rows at once.
        if first, let read = lowestWholeRow(), old.indexPath < read { return change }
        // A row starting below the view's top moves nothing above it.
        guard old.frame.minY < top else { return 0 }
        // A row crossing the top that was already on screen keeps its top, and `settle` holds its text.
        if old.frame.maxY > top, let entry, shown.contains(entry) { return 0 }
        return change
    }

    private func lowestWholeRow() -> IndexPath? {
        view.visibleCells.compactMap { ($0 as? TranscriptCell)?.isWhole == true ? view.indexPath(for: $0) : nil }.max()
    }

    func sizeForItem(_ chatLayout: CollectionViewChatLayout, at indexPath: IndexPath) -> ItemSize {
        guard let entry = source?.itemIdentifier(for: indexPath), let height = chat.rowHeights[entry] else { return .auto }
        return .estimated(CGSize(width: view.bounds.width, height: height))
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        let distance = view.contentSize.height + view.adjustedContentInset.bottom - view.bounds.height - view.contentOffset.y
        chat.fromEnd = distance
        guard scrolling else { return }
        let pinned = distance < 24
        if pinned != chat.pinned {
            UILog.info("transcript \(chat.name): \(pinned ? "follows the end" : "left the end"), \(Int(distance)) from it")
            chat.pinned = pinned
        }
        hold()
    }

    func scrollViewShouldScrollToTop(_ scrollView: UIScrollView) -> Bool {
        chat.pinned = false
        return true
    }
}

/// ChatLayout, with the transcript deciding how far a row's new height moves the view.
final class TranscriptLayout: CollectionViewChatLayout {
    var shift: (UICollectionViewLayoutAttributes, CGFloat) -> CGFloat = { _, _ in 0 }

    override func invalidationContext(
        forPreferredLayoutAttributes preferred: UICollectionViewLayoutAttributes,
        withOriginalAttributes original: UICollectionViewLayoutAttributes
    ) -> UICollectionViewLayoutInvalidationContext {
        // Asked before the model changes, while the view's offset and the row's frame still agree.
        let move = shift(original, preferred.size.height)
        let context = super.invalidationContext(forPreferredLayoutAttributes: preferred, withOriginalAttributes: original)
        context.contentOffsetAdjustment.y = move
        return context
    }
}

final class TranscriptCollectionView: UICollectionView {
    var laidOut: () -> Void = {}

    override func layoutSubviews() {
        // A row reaching its height takes it at once: animated, it would slide over its neighbours.
        UIView.performWithoutAnimation { super.layoutSubviews() }
        laidOut()
    }
}

/// A row as wide as the list and as tall as its content.
final class TranscriptCell: UICollectionViewCell {
    private var entry: TranscriptEntry?
    /// The height the row's content last drew at.
    private var drawn: CGFloat?

    override init(frame: CGRect) {
        super.init(frame: frame)
        // A row whose height is still on its way never draws over the next.
        clipsToBounds = true
    }

    required init?(coder: NSCoder) { fatalError("cells are made in code") }

    override func invalidateIntrinsicContentSize() {
        UIView.performWithoutAnimation { super.invalidateIntrinsicContentSize() }
    }

    /// The cell is as tall as what its row drew.
    var isWhole: Bool { drawn.map { abs($0 - bounds.height) <= 0.5 } ?? false }

    func show(_ new: TranscriptEntry) {
        if new != entry { drawn = nil }
        entry = new
    }

    func drew(_ height: CGFloat, of row: TranscriptEntry) {
        guard row == entry else { return }
        drawn = height
        // Later: the report arrives inside a layout pass, and UIKit drops a resize asked for there.
        DispatchQueue.main.async { [weak self] in
            guard let self, let drawn, abs(drawn - bounds.height) > 0.5 else { return }
            invalidateIntrinsicContentSize()
        }
    }

    override func preferredLayoutAttributesFitting(_ attributes: UICollectionViewLayoutAttributes) -> UICollectionViewLayoutAttributes {
        let fitted = attributes.copy() as! UICollectionViewLayoutAttributes
        // Until the row has drawn, a fitting pass sees only part of it (a reply measures as its
        // padding alone), so it keeps the height the layout already holds for it.
        if let drawn { fitted.size.height = drawn }
        return fitted
    }
}
#endif
