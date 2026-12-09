import Foundation

/// A line diff of two versions of a file, as the Files pane's changed-on-disk bar shows it: the version
/// on disk against the editor's text, `-` for a line only on disk, `+` for one only in the editor,
/// with a few lines of context round each change and a gap row for the lines left out.
public enum LineDiff {
    public enum Row: Equatable, Sendable {
        case same(String)
        /// A line only on disk.
        case removed(String)
        /// A line only in the editor.
        case added(String)
        /// This many unchanged lines are left out.
        case gap(Int)
    }

    public static func rows(onDisk: String, yours: String, context: Int = 3) -> [Row] {
        let theirs = lines(onDisk), mine = lines(yours)
        let change = mine.difference(from: theirs)
        var removed = Set<Int>(), inserted = Set<Int>()
        for step in change {
            switch step {
            case let .remove(offset, _, _): removed.insert(offset)
            case let .insert(offset, _, _): inserted.insert(offset)
            }
        }
        var all: [Row] = []
        var i = 0, j = 0
        while i < theirs.count || j < mine.count {
            if i < theirs.count, removed.contains(i) {
                all.append(.removed(theirs[i])); i += 1
            } else if j < mine.count, inserted.contains(j) {
                all.append(.added(mine[j])); j += 1
            } else {
                all.append(.same(theirs[i])); i += 1; j += 1
            }
        }
        let changed = all.indices.filter { if case .same = all[$0] { false } else { true } }
        guard !changed.isEmpty else { return [] }
        var keep = Set<Int>()
        for at in changed { keep.formUnion(max(0, at - context)...min(all.count - 1, at + context)) }
        var out: [Row] = []
        var left = 0
        for (at, row) in all.enumerated() {
            if keep.contains(at) {
                if left > 0 { out.append(.gap(left)); left = 0 }
                out.append(row)
            } else {
                left += 1
            }
        }
        if left > 0 { out.append(.gap(left)) }
        return out
    }

    private static func lines(_ text: String) -> [String] {
        text.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
    }
}
