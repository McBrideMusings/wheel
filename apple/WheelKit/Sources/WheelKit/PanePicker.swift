import Foundation

/// One thing the pane picker can open: `terminal`, `browser`, `agent:<name>`,
/// `bookmark:<url>`,
/// `plugin:<plugin>/<pane>`, `artifact:<scope>/<name>` or `settings`.
public struct PickerItem: Sendable, Equatable, Identifiable, Decodable {
    /// What a picked item turns the pane into. The order is the ranker's tie-break.
    public enum Kind: String, Sendable, Comparable, CaseIterable, Decodable {
        case terminal, browser, bookmark, agent, plugin, artifact, settings

        public static func < (a: Kind, b: Kind) -> Bool { a.rank < b.rank }

        private var rank: Int { Self.allCases.firstIndex(of: self) ?? Self.allCases.count }
    }

    public let id: String
    public let kind: Kind
    public let name: String
    /// An artifact's title; the name for everything else.
    public let title: String

    public init(id: String, kind: Kind, name: String, title: String? = nil) {
        self.id = id
        self.kind = kind
        self.name = name
        self.title = title ?? name
    }

    /// The title is a line of its own only when it says something the name does not.
    public var hasTitle: Bool { !title.unicodeScalars.elementsEqual(name.unicodeScalars) }

    /// The address a `bookmark` row opens.
    public var url: String? { kind == .bookmark ? String(id.dropFirst("bookmark:".count)) : nil }

    /// A folder's bookmarks as rows: the title, with the address under it.
    public static func bookmarks(_ entries: [BookmarkInfo]) -> [PickerItem] {
        entries.map { PickerItem(id: "bookmark:\($0.url)", kind: .bookmark, name: $0.title, title: $0.url) }
    }

    public static let terminal = PickerItem(id: "terminal", kind: .terminal, name: "Terminal")
    public static let browser = PickerItem(id: "browser", kind: .browser, name: "Browser")
    /// The list's own entry for Wheel's settings.
    public static let settings = PickerItem(id: "settings", kind: .settings, name: "Settings")
}

/// The pane picker an empty pane shows, as pure state: what it lists, what is typed and what Return
/// opens. The ranker is `clients/gpui/core/src/pane_picker.rs`'s, and both are held to
/// `clients/shared/pane-picker-ranker.json`.
public struct PanePicker: Sendable, Equatable {
    /// A ranked item: its score (lower first) and the unicode scalar offsets of its name and title
    /// the query matched.
    public struct Hit: Sendable, Equatable, Identifiable {
        public var id: String { item.id }
        public let item: PickerItem
        public let score: Float
        public let nameMatch: [Int]
        public let titleMatch: [Int]

        public init(item: PickerItem, score: Float = 0, nameMatch: [Int] = [], titleMatch: [Int] = []) {
            self.item = item
            self.score = score
            self.nameMatch = nameMatch
            self.titleMatch = titleMatch
        }
    }

    /// A quick button: Terminal, an agent wheeld knows (off when its program was not found), Browser.
    public struct Button: Sendable, Equatable, Identifiable {
        public var id: String { item.id }
        public let item: PickerItem
        public let found: Bool
    }

    public var query = "" { didSet { if query != oldValue { hits = Self.rank(items, query) } } }
    /// The rows while typing, best first; none at rest.
    public private(set) var hits: [Hit] = []
    public private(set) var buttons: [Button] = []
    public private(set) var plugins: [PickerItem] = []
    public private(set) var artifacts: [PickerItem] = []
    public private(set) var bookmarks: [PickerItem] = []

    public init(agents: [AgentInfo] = [], plugins: [PluginInfo] = [], artifacts: [ArtifactInfo] = [], bookmarks: [BookmarkInfo] = []) {
        list(agents: agents, plugins: plugins, artifacts: artifacts, bookmarks: bookmarks)
    }

    /// Takes a new listing; what is typed stays.
    public mutating func list(agents: [AgentInfo], plugins packages: [PluginInfo], artifacts listed: [ArtifactInfo], bookmarks marks: [BookmarkInfo] = []) {
        bookmarks = PickerItem.bookmarks(marks)
        buttons = [Button(item: .terminal, found: true)]
            + agents.map { Button(item: PickerItem(id: "agent:\($0.name)", kind: .agent, name: $0.title), found: $0.found) }
            + [Button(item: .browser, found: true)]
        // `plugin_ls` lists every copy of an id, the one a pane runs first.
        var seen = Set<String>()
        plugins = packages.filter { seen.insert($0.id).inserted }.flatMap { package in
            package.panes.filter { $0.items == nil }.map { PickerItem(id: "plugin:\(package.id)/\($0.id)", kind: .plugin, name: $0.title) }
        }
        artifacts = listed.sorted { a, b in
            if !a.name.unicodeScalars.elementsEqual(b.name.unicodeScalars) { return Self.before(a.name, b.name) }
            return a.scope == .project && b.scope != .project
        }.map { PickerItem(id: "artifact:\($0.id)", kind: .artifact, name: $0.name, title: $0.title) }
        hits = Self.rank(items, query)
    }

    /// Everything the field searches: the found quick buttons, Settings, the bookmarks, the plugin panes, the artifacts.
    public var items: [PickerItem] { buttons.filter(\.found).map(\.item) + [.settings] + bookmarks + plugins + artifacts }
    public var typing: Bool { !query.isEmpty }

    /// What Return opens: Terminal at rest, the best row while typing, nothing with no match.
    public var returnOpens: PickerItem? { typing ? hits.first?.item : .terminal }

    public var placeholder: String { "Search \(items.count)" }
    /// The text at the field's right: what Return opens at rest, the count while typing.
    public var count: String { typing ? "\(hits.count) of \(items.count)" : "↩ Terminal" }
    public var noMatch: String { "No match for “\(query)”" }
    public static let escapeHint = "esc clears"

    /// Every item the query keeps, best first: a name prefix (0), contiguous in the name (1),
    /// contiguous in the title (2), scattered in the name (3 + span/100), scattered in the title
    /// (4 + span/100); ties by kind, then name. Case-insensitive; an empty query keeps nothing.
    public static func rank(_ items: [PickerItem], _ query: String) -> [Hit] {
        let want = Array(query.lowercased().unicodeScalars)
        if want.isEmpty { return [] }
        return items.compactMap { score($0, want) }.sorted { a, b in
            if a.score != b.score { return a.score < b.score }
            if a.item.kind != b.item.kind { return a.item.kind < b.item.kind }
            let (x, y) = (a.item.name.lowercased(), b.item.name.lowercased())
            if !x.unicodeScalars.elementsEqual(y.unicodeScalars) { return before(x, y) }
            return before(a.item.name, b.item.name)
        }
    }

    /// Rust's string order: by scalar value, not Swift's canonical equivalence.
    private static func before(_ a: String, _ b: String) -> Bool {
        a.unicodeScalars.lexicographicallyPrecedes(b.unicodeScalars) { $0.value < $1.value }
    }

    private static func score(_ item: PickerItem, _ want: [Unicode.Scalar]) -> Hit? {
        guard let name = lowered(item.name) else { return nil }
        let title = item.hasTitle ? lowered(item.title) : nil
        if name.starts(with: want) { return Hit(item: item, score: 0, nameMatch: run(0, want.count)) }
        if let at = find(name, want) { return Hit(item: item, score: 1, nameMatch: run(at, want.count)) }
        if let title, let at = find(title, want) { return Hit(item: item, score: 2, titleMatch: run(at, want.count)) }
        if let offsets = scattered(name, want) { return Hit(item: item, score: 3 + span(offsets), nameMatch: offsets) }
        if let title, let offsets = scattered(title, want) { return Hit(item: item, score: 4 + span(offsets), titleMatch: offsets) }
        return nil
    }

    /// The text lowercased, or nil when lowercasing changes its length (`İ`): offsets into it would
    /// then point at the wrong characters.
    private static func lowered(_ text: String) -> [Unicode.Scalar]? {
        let scalars = Array(text.lowercased().unicodeScalars)
        return scalars.count == text.unicodeScalars.count ? scalars : nil
    }

    private static func find(_ text: [Unicode.Scalar], _ want: [Unicode.Scalar]) -> Int? {
        guard want.count <= text.count else { return nil }
        return stride(from: 0, through: text.count - want.count, by: 1).first { text[$0 ..< $0 + want.count].elementsEqual(want) }
    }

    private static func span(_ offsets: [Int]) -> Float {
        guard let first = offsets.first, let last = offsets.last else { return 0 }
        return Float(last - first) / 100
    }

    private static func run(_ start: Int, _ count: Int) -> [Int] { Array(stride(from: start, to: start + count, by: 1)) }

    /// The query's letters in order, over the tightest stretch of the text that holds them.
    static func scattered(_ text: [Unicode.Scalar], _ want: [Unicode.Scalar]) -> [Int]? {
        guard let head = want.first else { return nil }
        var best: [Int]?
        for start in text.indices where text[start] == head {
            var out = [start]
            var from = start + 1
            for c in want.dropFirst() {
                guard let i = text[from...].firstIndex(of: c) else { break }
                out.append(i)
                from = i + 1
            }
            if out.count == want.count, best.map({ span(out) < span($0) }) ?? true { best = out }
        }
        return best
    }
}
