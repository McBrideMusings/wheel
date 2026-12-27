/// What the phone's folder sheet lists for what has been typed: recent folders with nothing typed, the folders a name
/// matches, or a typed path's subfolders. The list reads upwards from the search field, so the best row is last.
public struct FolderPick: Equatable, Sendable {
    public var folders: [String] = []
    /// The typed folder itself, offered under its subfolders.
    public var use: String?
    /// Why the typed path lists nothing.
    public var missing: String?

    public init(folders: [String] = [], use: String? = nil, missing: String? = nil) {
        (self.folders, self.use, self.missing) = (folders, use, missing)
    }

    public static func of(spaces: [CommandPalette.OpenSpace], recents: [RecentDir], roots: [String],
                          listings: [String: CommandPalette.Listing], query: String) -> FolderPick {
        let query = query.trimmingCharacters(in: .whitespaces)
        if query.isEmpty {
            var seen = Set<String>()
            let newest = recents.sorted { $0.openedMs > $1.openedMs }.map(\.dir).filter { seen.insert($0).inserted }
            return FolderPick(folders: newest.reversed())
        }
        var pick = FolderPick()
        for row in CommandPalette.newSpaceRows(spaces: spaces, recents: recents, roots: roots, listings: listings, query: query) {
            switch row.item {
            case let .folder(path, _): pick.folders.append(path)
            case let .missing(path): pick.missing = path
            default: break
            }
        }
        pick.folders.reverse()
        if let (parent, rest) = CommandPalette.splitPath(query), rest.isEmpty, pick.missing == nil,
           listings[CommandPalette.listingKey(parent)] != nil {
            pick.use = CommandPalette.listingKey(parent)
        }
        return pick
    }

    /// The query listing the folder above `folder`; nil at `/` and `~`, which have none to name.
    public static func up(from folder: String) -> String? {
        guard folder != "/", folder != "~", let slash = folder.lastIndex(of: "/") else { return nil }
        return String(folder[...slash])
    }

    /// `path` with a leading home folder written `~`, for reading only.
    public static func tilde(_ path: String) -> String {
        let parts = path.split(separator: "/", omittingEmptySubsequences: false)
        guard parts.count >= 3, parts.first?.isEmpty == true, let top = parts.dropFirst().first,
              top == "Users" || top == "home" else { return path }
        return (["~"] + parts.dropFirst(3)).joined(separator: "/")
    }
}
