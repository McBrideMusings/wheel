import CryptoKit
import Foundation

/// Web panes: the daemon resolves each one's artifact to the folder its page sits in, serves it at
/// `/artifacts/<pane>/` and sends `pane_reload` when a file in it changes.
public enum WebPanes {
    /// A page wheeld serves for a pane: whose browser storage it keeps, and where it opens under
    /// `/artifacts/<pane>/`. A plugin's page (ADR-0080) keeps its storage as `plugin/<plugin>`,
    /// which no artifact can be called.
    public struct Served: Equatable, Sendable {
        public let artifact: ArtifactRef
        public let path: String
        public let store: UUID
    }

    /// Every pane in the layout that shows a page wheeld serves, a web pane's artifact or a plugin
    /// pane's page, by pane id.
    public static func panes(_ spaces: [SpaceInfo], server: String?) -> [String: Served] {
        var out: [String: Served] = [:]
        for space in spaces {
            for pane in space.allPanes {
                let shown: (artifact: ArtifactRef, path: String)
                if case let .web(artifact) = pane.kind {
                    shown = (artifact, "")
                } else if let page = pane.kind.pluginPage, let plugin = pane.kind.plugin?.plugin {
                    shown = (ArtifactRef(scope: .project, name: "plugin/\(plugin)"), page)
                } else {
                    continue
                }
                out[pane.id] = Served(artifact: shown.artifact, path: shown.path, store: store(server: server, cwd: space.dir(of: pane.id), artifact: shown.artifact))
            }
        }
        return out
    }

    /// The browser storage an artifact's page keeps: one per artifact, the same on every launch,
    /// so a page's `localStorage` outlives its pane and the app. A project artifact's name belongs
    /// to the directory its pane is in, so two projects with a `site` each get their own; a machine
    /// artifact is the same artifact in every space, so it gets one. Each paired wheeld `server` has
    /// its own of both, so none reads another's by naming it; nil is the Mac's local wheeld.
    public static func store(server: String?, cwd: String, artifact: ArtifactRef) -> UUID {
        let parts = artifact.scope == .machine
            ? ["machine", artifact.name]
            : ["project", cwd, artifact.name]
        return uuid((server.map { ["server", $0] } ?? []) + parts)
    }

    /// The id a client keys the web storage of the wheeld it is dialling by. While a code is
    /// `trying`, only that pairing names it: `saved` can still be the server that refused this
    /// client. Once kept, it is the kept host's key.
    public static func server(trying: Pairing?, saved: SavedHost?, dialing: Pairing) -> String {
        if trying == nil, let saved { return saved.key }
        let pairing = trying ?? dialing
        return pairing.server ?? pairing.url.absoluteString
    }

    /// The data store the paired wheeld `server`'s browser panes and embedded web pages keep their
    /// cookies and site data in.
    public static func siteStore(server: String) -> UUID {
        uuid(["site", server])
    }

    /// The first 16 bytes of a SHA-256 of `parts`, marked as an RFC 9562 version 8 UUID.
    private static func uuid(_ parts: [String]) -> UUID {
        let bytes = SHA256.hash(data: Data(parts.joined(separator: "\n").utf8)).prefix(16).enumerated().map { index, byte -> UInt8 in
            switch index {
            case 6: (byte & 0x0F) | 0x80
            case 8: (byte & 0x3F) | 0x80
            default: byte
            }
        }
        var id = UUID().uuid
        withUnsafeMutableBytes(of: &id) { $0.copyBytes(from: bytes) }
        return UUID(uuid: id)
    }

    /// The scheme a web pane's page is opened under. A page's browser storage is keyed by its
    /// origin, so the origin cannot hold the daemon's port: the client answers this scheme itself
    /// and fetches each request from the daemon, wherever it listens.
    public static let scheme = "wheel-page"

    /// Where a client opens web pane `pane`: `path` in its folder under a fixed origin, whatever
    /// address the daemon has. The path is empty for an artifact, whose page is the folder's own.
    public static func pageURL(pane: String, path: String = "") -> URL? {
        URL(string: "\(scheme)://pages/artifacts/\(pane)/\(path)")
    }

    /// The daemon's address for a request a page in `pane` made: the same path and query on the
    /// daemon's HTTP side (`ws` becomes `http`, `wss` becomes `https`). Nil for anything outside
    /// `/artifacts/<pane>/`.
    public static func daemonURL(for page: URL, daemon: URL, pane: String) -> URL? {
        guard page.scheme == scheme, var c = URLComponents(url: daemon, resolvingAgainstBaseURL: false),
              let from = URLComponents(url: page, resolvingAgainstBaseURL: false),
              from.percentEncodedPath.hasPrefix("/artifacts/\(pane)/") else { return nil }
        c.scheme = c.scheme == "wss" ? "https" : "http"
        c.percentEncodedPath = from.percentEncodedPath
        c.percentEncodedQuery = from.percentEncodedQuery
        return c.url
    }

    /// Whether a frame inside the page may load `target`: its own inline document (`about:srcdoc`,
    /// `about:blank`), which a page builds in place rather than loads from an address. The
    /// page's own address and every other address are the navigation rules' to judge, and the
    /// pane's main frame never navigates to `about:`.
    public static func allowsInlineFrame(_ target: URL, isMainFrame: Bool) -> Bool {
        !isMainFrame && target.scheme == "about" && ["srcdoc", "blank"].contains(target.absoluteString.dropFirst("about:".count))
    }

    /// The address with its query removed, so no log line holds one.
    public static func withoutQuery(_ url: URL) -> String {
        var parts = URLComponents(url: url, resolvingAgainstBaseURL: false)
        parts?.query = nil
        return parts?.string ?? url.path
    }

    /// The error's domain, code and failing address with its query removed. WebKit's
    /// `localizedDescription` can repeat the failing URL, query and token included.
    public static func describe(_ error: Error) -> String {
        let nsError = error as NSError
        var text = "\(nsError.domain) \(nsError.code)"
        if let failing = nsError.userInfo[NSURLErrorFailingURLErrorKey] as? URL {
            text += " \(withoutQuery(failing))"
        } else if let string = nsError.userInfo[NSURLErrorFailingURLStringErrorKey] as? String, let failing = URL(string: string) {
            text += " \(withoutQuery(failing))"
        }
        return text
    }
}
