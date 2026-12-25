import Foundation

/// One artifact as `artifact_ls` lists it (proto/src/lib.rs `ArtifactInfo`). The daemon keeps the
/// folder and the page to itself; a client picks by scope and name.
public struct ArtifactInfo: Sendable, Equatable, Identifiable, Decodable {
    public var id: String { "\(scope.rawValue)/\(name)" }
    public let scope: ArtifactScope
    public let name: String
    /// The entry's `title`, or the name when it declares none.
    public let title: String
    /// The entry's `description`: one sentence saying what the page is for. Nil when it has none.
    public let description: String?
    /// What is wrong with it, one line each. A problem artifact still opens: the pane serves what
    /// its root holds (ADR-0004).
    public let problems: [String]

    public init(scope: ArtifactScope, name: String, title: String? = nil, description: String? = nil, problems: [String] = []) {
        self.scope = scope
        self.name = name
        self.title = title ?? name
        self.description = description
        self.problems = problems
    }

    private enum CodingKeys: String, CodingKey { case scope, name, title, description, problems }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        scope = try c.decode(ArtifactScope.self, forKey: .scope)
        name = try c.decode(String.self, forKey: .name)
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? name
        description = try c.decodeIfPresent(String.self, forKey: .description)
        problems = try c.decodeIfPresent([String].self, forKey: .problems) ?? []
    }
}

/// One `[[bookmarks]]` entry as `bookmark_ls` lists it.
public struct BookmarkInfo: Sendable, Equatable, Decodable {
    public let title: String
    public let url: String

    public init(title: String, url: String) {
        self.title = title
        self.url = url
    }
}

/// A plugin package as `plugin_ls` lists it (proto/src/lib.rs `PluginInfo`), cut to what a client
/// picks a pane by.
public struct PluginInfo: Sendable, Equatable, Decodable {
    public struct Pane: Sendable, Equatable, Decodable {
        public let id: String
        public let title: String
        /// The feed of a pane that fills a footer or the usage strip with items; none to open.
        public let items: String?

        public init(id: String, title: String, items: String? = nil) {
            self.id = id
            self.title = title
            self.items = items
        }
    }

    public let id: String
    public let panes: [Pane]

    public init(id: String, panes: [Pane]) {
        self.id = id
        self.panes = panes
    }
}

/// Which `[[pane]]` of which plugin `pane_set_kind` shows.
public struct PluginPaneRef: Sendable, Equatable {
    public let plugin: String
    public let pane: String

    public init(plugin: String, pane: String) {
        self.plugin = plugin
        self.pane = pane
    }
}
