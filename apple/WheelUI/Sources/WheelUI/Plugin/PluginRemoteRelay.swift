import Foundation
import WheelKit

/// The reads and actions that plugin panes on other servers make of one server, over that server's own connection
/// (docs/plugin-runtime.md, Other servers). Each server's model holds one; a pane's `wheel.remote` names the server, and
/// its link hands the request to that server's relay, which sends it with `pane` set to the plugin address
/// `plugin:<plugin>/<pane>` and gives the answers back to the link.
@MainActor
public final class PluginRemoteRelay {
    private final class Read {
        weak var link: PluginPaneLink?
        let address: String
        let feed: String
        let params: JSONValue
        let asked: JSONValue
        var req: UInt64?
        init(link: PluginPaneLink, address: String, feed: String, params: JSONValue, asked: JSONValue) {
            self.link = link
            self.address = address
            self.feed = feed
            self.params = params
            self.asked = asked
        }
    }
    private final class Asker {
        weak var link: PluginPaneLink?
        init(_ link: PluginPaneLink) { self.link = link }
    }
    private var reads: [Read] = []
    private var actions: [UInt64: Asker] = [:]
    private let send: (ClientMsg) -> Void
    private let nextReq: () -> UInt64
    /// The server's name for people, for a refusal.
    private let name: () -> String
    /// Whether the server's link is up now: a read waits for it, an action is refused without it.
    public private(set) var connected = false

    public init(name: @escaping () -> String, send: @escaping (ClientMsg) -> Void, nextReq: @escaping () -> UInt64) {
        self.name = name
        self.send = send
        self.nextReq = nextReq
    }

    /// Read `feed` with `params` here for `link`, as `address`; `asked` is what the script gave `wheel.remote`.
    func subscribe(link: PluginPaneLink, address: String, feed: String, params: JSONValue, asked: JSONValue) {
        reads.removeAll { $0.link == nil || ($0.link === link && $0.asked == asked) }
        let read = Read(link: link, address: address, feed: feed, params: params, asked: asked)
        reads.append(read)
        if connected { ask(read) }
    }

    /// `link` reads `asked` no more: the server stops sending it once no reader here does.
    func release(link: PluginPaneLink, asked: JSONValue) {
        guard let at = reads.firstIndex(where: { $0.link === link && $0.asked == asked }) else { return }
        let gone = reads.remove(at: at)
        let shared = reads.contains { $0.link != nil && $0.address == gone.address && $0.feed == gone.feed && $0.params == gone.params }
        if !shared, connected { send(.feedUnsubscribe(req: nil, pane: gone.address, feed: gone.feed, params: gone.params)) }
    }

    /// Invoke `action` with `args` here for `link`, as `address`; the refusal when the link is down.
    func action(link: PluginPaneLink, address: String, action: String, args: JSONValue) -> String? {
        guard connected else { return "\(name()) is not connected now" }
        let req = nextReq()
        actions[req] = Asker(link)
        send(.pluginAction(req: req, pane: address, action: action, args: args))
        return nil
    }

    /// The server's link came up: it holds no subscription yet, so every read asks again.
    public func connectedAgain() {
        connected = true
        reads.removeAll { $0.link == nil }
        for read in reads { ask(read) }
    }

    /// The link dropped: nothing in flight is answered. The reads stay and ask again when it comes up.
    public func dropped() {
        connected = false
        for read in reads { read.req = nil }
        let lost = actions
        actions = [:]
        for asker in lost.values { asker.link?.remoteResult(.failure(RemoteError(message: "lost the connection to \(name())"))) }
    }

    /// The server left the phone's list: every pane reading it hears `message`, and nothing is read here any more.
    public func cut(_ message: String) {
        let gone = reads
        reads = []
        connected = false
        for read in gone { read.link?.remoteFailed(asked: read.asked, message: message) }
    }

    private func ask(_ read: Read) {
        let req = nextReq()
        read.req = req
        send(.feedSubscribe(req: req, pane: read.address, feed: read.feed, params: read.params))
    }

    /// Take one message from the server; true when it was for a relay.
    @discardableResult
    public func handle(_ msg: ServerMsg) -> Bool {
        switch msg {
        case let .feedUpdate(_, pane, feed, params, value, patch, stale):
            let readers = reads.filter { $0.address == pane && $0.feed == feed && $0.params == params }
            for read in readers { read.link?.remoteFeed(asked: read.asked, value: value, patch: patch, stale: stale) }
            return !readers.isEmpty
        case let .pluginAction(req, _, _, result):
            guard let asker = actions.removeValue(forKey: req) else { return false }
            asker.link?.remoteResult(.success(result))
            return true
        case let .error(req?, _, message):
            if let asker = actions.removeValue(forKey: req) {
                asker.link?.remoteResult(.failure(RemoteError(message: message)))
                return true
            }
            // The server keeps one forward per feed, whose errors carry the latest reader's req: every reader of that
            // feed hears it. A failed feed is not held, so the pane's next read asks again.
            guard let hit = reads.first(where: { $0.req == req }) else { return false }
            let failed = reads.filter { $0.address == hit.address && $0.feed == hit.feed && $0.params == hit.params }
            reads.removeAll { r in failed.contains { $0 === r } }
            for read in failed { read.link?.remoteFailed(asked: read.asked, message: message) }
            return true
        default:
            return false
        }
    }
}

struct RemoteError: Error {
    let message: String
}
