import Foundation

/// What home's search finds.
public enum SpaceSearch {
    /// Whether the query is in any of the fields, case and accents aside. An empty query finds everything.
    public static func matches(_ query: String, _ fields: [String]) -> Bool {
        query.isEmpty || fields.contains { $0.localizedStandardContains(query) }
    }

    /// A pane's directory without the account's home, so the account's name finds nothing.
    public static func folder(_ path: String) -> String {
        path.replacingOccurrences(of: "^/(Users|home)/[^/]+", with: "", options: .regularExpression)
    }
}
