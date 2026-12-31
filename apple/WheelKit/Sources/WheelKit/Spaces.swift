import Foundation

/// The daemon's layout (proto/src/lib.rs SpaceInfo, Node, PaneKind). The daemon owns it
/// (ADR-0001): a client renders the latest `spaces` broadcast and changes it only by sending ops.

/// One project's workspace: a split tree of panes, each holding its own directory.
public struct SpaceInfo: Decodable, Sendable, Equatable, Identifiable {
    public let id: String
    public let name: String
    public var root: Node
    /// The pane this client has focused in this space. The daemon keeps no focus (ADR-0022), so it
    /// is not decoded: a client sets it as the person moves between panes, and carries it over when
    /// a new layout arrives. Until it is set, it is the first pane.
    public var focus: String
    /// The highest status among its panes; nil when no pane runs an agent. Settable for
    /// `status_changed`.
    public var status: PaneStatus?
    /// Each pane's status, by pane id; a pane that runs no agent has none.
    public var paneStatuses: [String: PaneStatus]
    /// Panes popped out of the grid: each tree is a floating window over it. wheeld also lists where
    /// those windows sit (`frames`); this package does not read it, since the phone has no floating windows.
    public var popped: [Node]
    /// The space's tray: one pane leaf each, running and shown nowhere.
    public var backgrounded: [Node]
    /// What each pane is called, by pane id: the name a person or an agent gave it, else the title
    /// its program set. A pane with neither has none.
    public var paneNames: [String: String]
    /// The directory each pane is in, by pane id. A pane saved without one has none.
    public var paneDirs: [String: String]
    /// The program in each terminal pane's foreground, by pane id.
    public var panePrograms: [String: String]
    /// Each mirror pane drawn as its source, by the mirror's id (`resolvingMirrors`). Empty as
    /// decoded: a mirror's source can sit in another space.
    public var mirrors: [String: MirrorShown] = [:]

    public init(id: String, name: String, root: Node, focus: String,
                status: PaneStatus? = nil, paneStatuses: [String: PaneStatus] = [:],
                popped: [Node] = [], backgrounded: [Node] = [], paneNames: [String: String] = [:],
                paneDirs: [String: String] = [:], panePrograms: [String: String] = [:]) {
        self.id = id
        self.name = name
        self.root = root
        self.focus = focus
        self.status = status
        self.paneStatuses = paneStatuses
        self.popped = popped
        self.backgrounded = backgrounded
        self.paneNames = paneNames
        self.paneDirs = paneDirs
        self.panePrograms = panePrograms
    }

    /// The directory pane `pane` is in; empty for a pane that has none.
    public func dir(of pane: String) -> String { paneDirs[pane] ?? "" }

    /// The space's folder as the person sees it: the first pane's directory, empty when it has none.
    public var dir: String { root.readingOrder.first.map { dir(of: $0.id) } ?? "" }

    private enum K: String, CodingKey { case id, name, root, status, popped, backgrounded }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.decode(String.self, forKey: .name)
        root = try c.decode(Node.self, forKey: .root)
        focus = root.readingOrder.first?.id ?? ""
        // A status this build can't read is no status, not a failed layout frame.
        status = try? c.decodeIfPresent(PaneStatus.self, forKey: .status)
        popped = try c.decodeIfPresent([Node].self, forKey: .popped) ?? []
        backgrounded = try c.decodeIfPresent([Node].self, forKey: .backgrounded) ?? []
        var fields = (try? c.decode(LeafFields.self, forKey: .root)) ?? LeafFields()
        for key in [K.popped, K.backgrounded] {
            for tree in (try? c.decodeIfPresent([LeafFields].self, forKey: key)) ?? [] { fields.merge(tree) }
        }
        paneStatuses = fields.statuses
        paneNames = fields.names
        paneDirs = fields.dirs
        panePrograms = fields.programs
    }
}

/// Where a pane is in its space: in the grid, popped out, or in the tray.
public enum PaneSite: String, Sendable, Equatable {
    case grid, popped, backgrounded
}

extension SpaceInfo {
    /// Every pane the space holds, wherever it is: the grid, each popped tree, then the tray.
    public var allPanes: [(id: String, kind: PaneKind)] {
        root.panes + popped.flatMap(\.panes) + backgrounded.flatMap(\.panes)
    }

    /// The panes whose terminal, agent or page belong to this space: every pane but its mirrors,
    /// which draw another pane's. A lookup by terminal, agent or page reads these.
    public var ownedPanes: [(id: String, kind: PaneKind)] {
        allPanes.filter { mirrors[$0.id] == nil }
    }

    /// Where `pane` is, or nil when the space does not hold it.
    public func site(of pane: String) -> PaneSite? {
        if root.panes.contains(where: { $0.id == pane }) { return .grid }
        if popped.contains(where: { $0.panes.contains { $0.id == pane } }) { return .popped }
        if backgrounded.contains(where: { $0.panes.contains { $0.id == pane } }) { return .backgrounded }
        return nil
    }

    /// The tree holding `pane`: the grid's root, the popped window's tree or the tray leaf; nil when the space does not hold it.
    public func tree(holding pane: String) -> Node? {
        ([root] + popped + backgrounded).first { $0.panes.contains { $0.id == pane } }
    }

    /// The pane this client keeps focused when the space becomes `new`: the same pane while `new` holds
    /// it anywhere (grid, popped out or backgrounded), else the grid pane that now sits where it was in
    /// reading order (a closed pane's neighbour).
    public func focusKept(in new: SpaceInfo) -> String {
        if new.site(of: focus) != nil { return focus }
        let now = new.root.readingOrder.map(\.id)
        guard !now.isEmpty else { return focus }
        let was = self.root.readingOrder.map(\.id).firstIndex(of: focus) ?? 0
        return now[min(was, now.count - 1)]
    }

    /// Most layers a pane-count stack draws.
    public static let stackLimit = 4

    /// Layers a pane-count stack draws: one per pane, at most `stackLimit`.
    public var stackLayers: Int { min(max(root.panes.count, 1), Self.stackLimit) }

    /// The first pane's kind, which the front layer's glyph shows.
    public var firstPaneKind: PaneKind { root.panes.first?.kind ?? .empty }
}

/// The `status`, `pane_name` and `pane_title` fields of a split tree, by pane id, read apart from the layout.
private struct LeafFields: Decodable {
    var statuses: [String: PaneStatus] = [:]
    var names: [String: String] = [:]
    var dirs: [String: String] = [:]
    var programs: [String: String] = [:]

    private enum K: String, CodingKey { case id, status, a, b, pane_name, pane_title, cwd, program }
    private struct Program: Decodable { let name: String }

    init() {}

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        if let status = try? c.decodeIfPresent(PaneStatus.self, forKey: .status) {
            statuses[try c.decode(String.self, forKey: .id)] = status
        }
        let named = (try? c.decodeIfPresent(String.self, forKey: .pane_name)) ?? nil
        let titled = (try? c.decodeIfPresent(String.self, forKey: .pane_title)) ?? nil
        if let name = named ?? titled { names[try c.decode(String.self, forKey: .id)] = name }
        if let dir = (try? c.decodeIfPresent(String.self, forKey: .cwd)) ?? nil { dirs[try c.decode(String.self, forKey: .id)] = dir }
        if let program = (try? c.decodeIfPresent(Program.self, forKey: .program)) ?? nil { programs[try c.decode(String.self, forKey: .id)] = program.name }
        for side in [K.a, K.b] {
            if let tree = try c.decodeIfPresent(LeafFields.self, forKey: side) { merge(tree) }
        }
    }

    mutating func merge(_ other: LeafFields) {
        statuses.merge(other.statuses) { $1 }
        names.merge(other.names) { $1 }
        dirs.merge(other.dirs) { $1 }
        programs.merge(other.programs) { $1 }
    }
}

/// A mirror pane as a client draws it: the pane it shows and the title naming that pane,
/// `<space> · <pane name>`.
public struct MirrorShown: Sendable, Equatable {
    public let source: String
    public let title: String
}

extension Array where Element == SpaceInfo {
    /// The pane `pane` shows: itself, or the source of a mirror. Nil when either is missing or the
    /// source is a mirror itself. The same lookup as `wheel_proto::shown_pane`.
    public func shownPane(_ pane: String) -> (id: String, kind: PaneKind)? {
        func find(_ id: String) -> (id: String, kind: PaneKind)? {
            lazy.flatMap(\.allPanes).first { $0.id == id }
        }
        guard let found = find(pane) else { return nil }
        guard let source = found.kind.mirrorSource else { return found }
        guard let shown = find(source), shown.kind.mirrorSource == nil else { return nil }
        return shown
    }

    /// Each mirror drawn as its source: the source's kind under the mirror's own id, so whatever
    /// attaches by kind (a terminal, an agent, a page) attaches to the source's, and the mirror's
    /// title in `mirrors`. A mirror whose source is gone stays `unknown`.
    public func resolvingMirrors() -> [SpaceInfo] {
        map { space in
            var space = space
            var mirrors: [String: MirrorShown] = [:]
            func resolve(_ node: Node) -> Node {
                switch node {
                case let .pane(id, kind):
                    guard kind.mirrorSource != nil, let shown = shownPane(id),
                          let home = first(where: { $0.site(of: shown.id) != nil }) else { return node }
                    mirrors[id] = MirrorShown(source: shown.id, title: "\(home.name) · \(home.paneNames[shown.id] ?? shown.kind.name)")
                    return .pane(id: id, kind: shown.kind)
                case let .split(id, axis, ratio, a, b):
                    return .split(id: id, axis: axis, ratio: ratio, a: resolve(a), b: resolve(b))
                }
            }
            space.root = resolve(space.root)
            space.popped = space.popped.map(resolve)
            space.backgrounded = space.backgrounded.map(resolve)
            space.mirrors = mirrors
            return space
        }
    }
}

/// `horizontal` puts `a` left of `b`; `vertical` puts `a` above `b`.
public enum Axis: String, Decodable, Sendable {
    case horizontal, vertical
}

/// Which side of a pane a split puts the new pane on.
public enum Dir: String, Sendable, CaseIterable {
    case left, right, up, down
}

/// What `pane_set_kind` turns a pane into.
public enum NewPaneKind: String, Sendable, CaseIterable {
    /// `web` needs an artifact's name, sent beside it as `artifact` with an optional `scope`;
    /// `browser` takes an optional `url` and opens the `browser.homepage` setting without one.
    /// `plugin` needs the plugin pane to show, sent beside it as `plugin`.
    case empty, terminal, web, browser, plugin, settings
}

/// What `pane_start` puts in a pane: a shell, or an agent running the daemon's agent
/// command, both in the space's directory.
public enum StartKind: String, Sendable, CaseIterable {
    case terminal, agent
}

/// The two ways a pane shows a Claude Code conversation: wheel's agent chat, or the Claude Code
/// TUI in a terminal.
public enum ConversationView: String, Sendable, CaseIterable {
    case agent, terminal
}

/// The coding agent running in a terminal pane, as the daemon last sampled it: which one
/// (`claude`, `codex`) and the id of its conversation.
public struct TermAgent: Sendable, Equatable {
    public let name: String
    public let conversation: String
    /// How full the agent's context window is, as the daemon read it from the agent's transcript.
    public let context: ContextUse?

    public init(name: String, conversation: String, context: ContextUse? = nil) {
        self.name = name
        self.conversation = conversation
        self.context = context
    }

    /// Whether the pane can show this agent's conversation the other way: Claude Code and Codex.
    public var switchesView: Bool { PaneKind.switchableAgents.contains(name) }
}

extension PaneKind {
    /// The agents whose conversation a pane shows either in a terminal or as a chat.
    public static let switchableAgents: Set<String> = ["claude", "codex"]

    /// The other way this pane can show its conversation: a chat for a terminal running one of
    /// the switchable agents (when `agentFound` says its program is installed), the agent's own
    /// terminal for an agent pane running one. Nil when it has only one.
    public func otherView(agentFound: (String) -> Bool) -> ConversationView? {
        switch self {
        case let .terminal(_, agent):
            guard let agent, agent.switchesView, agentFound(agent.name) else { return nil }
            return .agent
        case let .agent(_, harness, _):
            return PaneKind.switchableAgents.contains(harness) ? .terminal : nil
        default:
            return nil
        }
    }
}

/// Which registry an artifact belongs to: `project` is the space's own, `machine` is every project
/// on this machine. The daemon resolves the folder; a client never sees or sends a path.
public enum ArtifactScope: String, Decodable, Sendable, CaseIterable {
    case project, machine
}

/// Which artifact a web pane shows: a scope and a name, never a path.
public struct ArtifactRef: Sendable, Equatable {
    public let scope: ArtifactScope
    public let name: String

    public init(scope: ArtifactScope, name: String) {
        self.scope = scope
        self.name = name
    }

    /// One plain name: not empty, no slash, not `.` or `..`, and not starting with `.` or `-`.
    /// The daemon's `ArtifactRef::new` applies the same rule (`proto/src/lib.rs`, `plain_name`),
    /// so a name this rejects is one the daemon would refuse too.
    static func isPlainName(_ name: String) -> Bool {
        // Bytes, not Characters: a combining mark after `-` makes one Character that `hasPrefix`
        // would miss, where the daemon's byte-level check refuses it.
        let bytes = name.utf8
        guard let first = bytes.first else { return false }
        return first != UInt8(ascii: ".") && first != UInt8(ascii: "-") && !bytes.contains(UInt8(ascii: "/"))
    }
}

/// What a pane shows.
public enum PaneKind: Sendable, Equatable {
    /// Not chosen yet: the pane asks what it shows.
    case empty
    /// A shell; `agent` is the coding agent running in it, when the daemon has seen one.
    case terminal(term: String, agent: TermAgent? = nil)
    /// The artifact `artifact` names, served by the daemon at `/artifacts/<pane>/`.
    case web(artifact: ArtifactRef)
    /// An ordinary browser opened at `url`: the open internet, with chrome, where a web pane is
    /// one page a project ships with none. Each client's browser browses on its own; the layout
    /// holds only where a pane opens.
    case browser(url: String)
    /// An agent the pane owns, running the program named `harness`: it ends when the pane
    /// closes or changes kind. `visited` is every conversation the pane has shown, oldest first,
    /// the last being the one it shows now; empty from a wheeld that does not keep it.
    case agent(agent: String, harness: String, visited: [String] = [])
    /// A kind this build does not know, or a known one it could not read. `raw` is every field
    /// the daemon sent beside the pane's `node` and `id`, kept so the client can show it; the
    /// daemon saves it back unchanged.
    case unknown(kind: String, raw: [String: JSONValue])

    /// Whether changing this pane to another kind ends a shell or an agent, which a client
    /// asks about first.
    public var endsAnAgent: Bool {
        switch self {
        case .terminal, .agent: true
        default: false
        }
    }

    /// Whether a phone's pane menu offers Reload: every kind this build knows but an empty pane, and a browser,
    /// whose panel has its own.
    public var offersReload: Bool {
        ["terminal", "web", "agent", "plugin", "files", "settings"].contains(name)
    }

    public var name: String {
        switch self {
        case .empty: "empty"
        case .terminal: "terminal"
        case .web: "web"
        case .browser: "browser"
        case .agent: "agent"
        case let .unknown(kind, _): kind
        }
    }

    /// The plugin and the pane of it a plugin pane runs (`kind = "plugin"`, ADR-0041), which this
    /// build carries as `unknown` with its fields; nil for any other pane.
    public var plugin: (plugin: String, pane: String)? {
        guard case let .unknown("plugin", raw) = self, case let .string(plugin)? = raw["plugin"], case let .string(pane)? = raw["pane"] else { return nil }
        return (plugin, pane)
    }

    /// The web page a plugin pane shows in place of a script (ADR-0080): its path under
    /// `/artifacts/<pane>/`, percent-encoded; nil for one that runs a script and for any other pane.
    public var pluginPage: String? {
        guard plugin != nil, case let .unknown(_, raw) = self, case let .string(page)? = raw["page"] else { return nil }
        return page
    }

    /// The folder a Files pane serves and, for a one-file pane, the file under it (`kind = "files"`,
    /// ADR-0068), which this build carries as `unknown` with its fields; nil for any other pane.
    /// Both are absolute paths on the pane's wheeld. `free` is whether the pane may change its folder.
    public var files: (root: String, file: String?, free: Bool)? {
        guard case let .unknown("files", raw) = self, case let .string(root)? = raw["root"] else { return nil }
        let free = raw["free"] == .bool(true)
        if case let .string(file)? = raw["file"] { return (root, file, free) }
        return (root, nil, free)
    }

    /// The pane a mirror pane draws (`kind = "mirror"`), which this build carries as `unknown`
    /// with its fields; nil for any other pane.
    public var mirrorSource: String? {
        guard case let .unknown("mirror", raw) = self, case let .string(source)? = raw["source"] else { return nil }
        return source
    }
}

/// A split tree, after Ghostty's: every leaf is a pane, every inner node splits its area in two.
public indirect enum Node: Sendable, Equatable {
    case pane(id: String, kind: PaneKind)
    /// `ratio` is the share of the split `a` takes.
    case split(id: String, axis: Axis, ratio: Double, a: Node, b: Node)

    public var id: String {
        switch self {
        case let .pane(id, _), let .split(id, _, _, _, _): id
        }
    }

    /// Every pane in the tree, in order.
    public var panes: [(id: String, kind: PaneKind)] {
        switch self {
        case let .pane(id, kind): [(id, kind)]
        case let .split(_, _, _, a, b): a.panes + b.panes
        }
    }

    /// Whether `other` has the same panes in the same splits: ids, axes and ratios, whatever the
    /// panes show. A status report (an agent's context use, a browser's URL) changes a pane's kind
    /// but never the shape.
    public func sameShape(as other: Node) -> Bool {
        switch (self, other) {
        case let (.pane(a, _), .pane(b, _)): a == b
        case let (.split(ia, xa, ra, aa, ba), .split(ib, xb, rb, ab, bb)):
            ia == ib && xa == xb && ra == rb && aa.sameShape(as: ab) && ba.sameShape(as: bb)
        default: false
        }
    }
}

extension Node: Decodable {
    private enum K: String, CodingKey { case node, id, axis, ratio, a, b }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        let id = try c.decode(String.self, forKey: .id)
        switch try c.decode(String.self, forKey: .node) {
        case "split":
            self = .split(id: id, axis: try c.decode(Axis.self, forKey: .axis), ratio: try c.decode(Double.self, forKey: .ratio),
                          a: try c.decode(Node.self, forKey: .a), b: try c.decode(Node.self, forKey: .b))
        case "pane":
            var raw = try decoder.singleValueContainer().decode([String: JSONValue].self)
            raw["node"] = nil
            raw["id"] = nil
            raw["status"] = nil
            // A pane this build can't read — an unknown kind, or a known one missing its fields —
            // is shown as unsupported rather than failing the whole layout frame.
            switch (raw["kind"], raw["term"], raw["name"], raw["agent"]) {
            case (.string("empty"), _, _, _): self = .pane(id: id, kind: .empty)
            case let (.string("terminal"), .string(term), _, _):
                var agent: TermAgent?
                if case let .object(fields)? = raw["agent"], case let .string(name)? = fields["name"], case let .string(conversation)? = fields["conversation"] {
                    var context: ContextUse?
                    if case let .object(c)? = fields["context"], case let .number(used)? = c["used"], case let .number(size)? = c["size"], used.isFinite, size.isFinite, used >= 0, size >= 0, used < 1e15, size < 1e15 {
                        context = ContextUse(used: UInt64(used), size: UInt64(size))
                    }
                    agent = TermAgent(name: name, conversation: conversation, context: context)
                }
                self = .pane(id: id, kind: .terminal(term: term, agent: agent))
            case let (.string("web"), _, .string(name), _):
                if case let .string(scope) = raw["scope"] ?? .null, let scope = ArtifactScope(rawValue: scope), ArtifactRef.isPlainName(name) {
                    self = .pane(id: id, kind: .web(artifact: ArtifactRef(scope: scope, name: name)))
                } else {
                    self = .pane(id: id, kind: .unknown(kind: "web", raw: raw))
                }
            case (.string("browser"), _, _, _):
                if case let .string(url) = raw["url"] ?? .null {
                    self = .pane(id: id, kind: .browser(url: url))
                } else {
                    self = .pane(id: id, kind: .unknown(kind: "browser", raw: raw))
                }
            case let (.string("agent"), _, _, .string(agent)):
                if case let .string(harness) = raw["harness"] ?? .null {
                    var visited: [String] = []
                    if case let .array(ids)? = raw["visited"] {
                        visited = ids.compactMap { if case let .string(id) = $0 { id } else { nil } }
                    }
                    self = .pane(id: id, kind: .agent(agent: agent, harness: harness, visited: visited))
                } else {
                    self = .pane(id: id, kind: .unknown(kind: "agent", raw: raw))
                }
            case let (.string(kind), _, _, _): self = .pane(id: id, kind: .unknown(kind: kind, raw: raw))
            default: self = .pane(id: id, kind: .unknown(kind: "unnamed", raw: raw))
            }
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .node, in: c, debugDescription: "unknown node \(other)")
        }
    }
}

/// Any JSON value, for fields this build does not model.
public enum JSONValue: Decodable, Sendable, Equatable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSONValue])
    case object([String: JSONValue])

    public init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null }
        else if let v = try? c.decode(Bool.self) { self = .bool(v) }
        else if let v = try? c.decode(Double.self) { self = .number(v) }
        else if let v = try? c.decode(String.self) { self = .string(v) }
        else if let v = try? c.decode([JSONValue].self) { self = .array(v) }
        else { self = .object(try c.decode([String: JSONValue].self)) }
    }

    /// The value as Foundation objects, for JSONSerialization.
    public var foundation: Any {
        switch self {
        case .null: NSNull()
        case let .bool(v): v
        case let .number(v): v
        case let .string(v): v
        case let .array(v): v.map(\.foundation)
        case let .object(v): v.mapValues(\.foundation)
        }
    }
}
