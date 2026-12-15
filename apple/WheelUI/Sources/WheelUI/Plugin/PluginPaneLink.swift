import Foundation
import WheelKit

/// A plugin pane on a client that talks to wheeld in `ClientMsg` and `ServerMsg` (the iPhone app): the `PluginPane`
/// and the requests that feed it. It asks for the script (`pluginSource`), subscribes the feeds the script reads, sends
/// its `wheel.action`s, and takes each reply and push in `handle`, which the app model calls for every wheeld message.
/// A script saved on the Mac arrives as an unasked `pluginSource` and reloads the pane with its state kept.
@MainActor
public final class PluginPaneLink {
    public let pane: String
    public let plugin = PluginPane()
    private let send: (ClientMsg) -> Void
    private let nextReq: () -> UInt64
    private enum Step {
        case source
        case feed(String, JSONValue)
        case unsubscribe
        case action(String)
    }
    private var pending: [UInt64: Step] = [:]
    /// False between `dropped` and the next `start`: a `wheel.action` then fails at once instead of waiting on a reply
    /// that cannot come, and feed changes wait for `start`.
    private var live = true
    /// Where `wheel.local` values live: this device, keyed by `server`, the plugin and the pane.
    private let local: PluginLocalStore
    private let server: String
    /// The servers this phone is connected to, in its order, as `wheel.servers` lists them: `{server, name, up, here}`.
    public var servers: () -> JSONValue = { .array([]) }
    /// The relay of the server with that key, which reads that server for this pane; nil for one the phone does not hold.
    public var relay: (String) -> PluginRemoteRelay? = { _ in nil }
    /// Show pane `pane` of the server with that key on this device; nil once asked, else why it cannot.
    public var reveal: (_ server: String, _ pane: String) -> String? = { _, _ in "this device cannot show panes" }
    /// The `wheel.servers` value its readers were last given.
    private var serversServed: JSONValue?
    /// The servers this client is connected to, which it serves itself (docs/plugin-runtime.md, Other servers).
    public static let serversFeed = "wheel.servers"
    /// The feed and the action that reach this pane's plugin on another of those servers.
    public static let remote = "wheel.remote"
    /// The action that shows a pane, on this server or another the device is connected to.
    public static let showPane = "wheel.show"

    /// `context` is what the script's `view` gets beside its feeds: `pane`, `space`, `cwd`, `plugin` and `plugin_pane`.
    public init(pane: String, context: [String: JSONValue], server: String = "", local: PluginLocalStore = PluginLocalStore(url: nil),
                send: @escaping (ClientMsg) -> Void, nextReq: @escaping () -> UInt64) {
        self.pane = pane
        self.server = server
        self.local = local
        self.send = send
        self.nextReq = nextReq
        plugin.context = context
        plugin.onFeeds = { [weak self] subscribe, unsubscribe in
            guard let self else { return }
            // The device's own values need no connection.
            for (feed, params) in subscribe where feed == PluginLocalStore.feed { self.serveLocal(params) }
            for (feed, params) in subscribe where feed == Self.serversFeed { self.serveServers(params) }
            for (feed, params) in subscribe where feed == Self.remote { self.remoteSubscribe(params) }
            for (feed, params) in unsubscribe where feed == Self.remote {
                if let server = params.dictionaryValue?["server"]?.stringValue { self.relay(server)?.release(link: self, asked: params) }
            }
            let mine: Set<String> = [PluginLocalStore.feed, Self.serversFeed, Self.remote]
            let subscribe = subscribe.filter { !mine.contains($0.0) }
            let unsubscribe = unsubscribe.filter { !mine.contains($0.0) }
            // Offline, the pane keeps its feeds' last values; `start` subscribes what it reads by then.
            guard self.live else { return }
            for (feed, params) in unsubscribe {
                let req = self.nextReq()
                self.pending[req] = .unsubscribe
                self.send(.feedUnsubscribe(req: req, pane: self.pane, feed: feed, params: params))
            }
            for (feed, params) in subscribe { self.subscribe(feed, params) }
        }
        plugin.onAction = { [weak self] action, args in
            guard let self else { return }
            if action == PluginLocalStore.put || action == PluginLocalStore.delete {
                self.runLocal(action, args)
                return
            }
            if action == Self.remote {
                self.remoteAction(args)
                return
            }
            if action == Self.showPane {
                self.showPaneAction(args)
                return
            }
            guard self.live else {
                // The script is inside `update` or `view` now; its answer comes as the next message, as a reply would.
                Task { @MainActor [weak self] in self?.plugin.actionFailed(action: action, message: "no connection to wheeld") }
                return
            }
            let req = self.nextReq()
            self.pending[req] = .action(action)
            self.send(.pluginAction(req: req, pane: self.pane, action: action, args: args))
        }
    }

    /// Ask for the script, and subscribe again every feed the pane reads. Called when the pane is made and again on each
    /// new connection to wheeld, whose subscriptions start empty.
    public func start() {
        live = true
        let req = nextReq()
        pending[req] = .source
        send(.pluginSource(req: req, pane: pane))
        let mine: Set<String> = [PluginLocalStore.feed, Self.serversFeed, Self.remote]
        for (feed, params) in plugin.feeds where !mine.contains(feed) { subscribe(feed, params) }
    }

    /// The connection to wheeld dropped: every request waiting on it is lost. The pane keeps its last view and says so
    /// until `start` on the next connection loads the script again.
    public func dropped() {
        live = false
        let lost = pending
        pending = [:]
        for case let .action(name) in lost.values { plugin.actionFailed(action: name, message: "lost the connection to wheeld") }
        plugin.fail(message: "lost the connection to wheeld, retrying")
    }

    public func close() {
        plugin.close()
        pending = [:]
    }

    private var owner: (plugin: String, pane: String)? {
        guard case let .string(plugin)? = plugin.context["plugin"] else { return nil }
        return (plugin, pane)
    }

    /// The value of the script's `wheel.local` feed `{key}`, from this device: `{key, value}`, or null when none is saved.
    private func serveLocal(_ params: JSONValue) {
        guard let owner, case let .string(key)? = params.dictionaryValue?["key"] else { return }
        let value = local.get(server: server, plugin: owner.plugin, pane: owner.pane, key: key)
            .map { JSONValue.object(["key": .string(key), "value": $0]) } ?? .null
        // Inside the script's own render: the value arrives on the next main-queue turn, as wheeld's would.
        Task { @MainActor [weak self] in
            self?.plugin.feedUpdate(feed: PluginLocalStore.feed, params: params.foundation, value: value.foundation, patch: nil)
        }
    }

    /// `wheel.local.put {key, value}` and `wheel.local.delete {key}`: save or remove the value here, answer the script as
    /// wheeld's store does (`{key}`, and `{key, deleted}` for a delete), and give each reader of that key its new value.
    private func runLocal(_ action: String, _ args: JSONValue) {
        guard let owner, case let .string(key)? = args.dictionaryValue?["key"] else {
            plugin.actionFailedLater(action: action, message: "\(action) needs a text `key`")
            return
        }
        let result: JSONValue
        if action == PluginLocalStore.put {
            local.put(server: server, plugin: owner.plugin, pane: owner.pane, key: key, value: args.dictionaryValue?["value"] ?? .null)
            result = .object(["key": .string(key)])
        } else {
            let deleted = local.delete(server: server, plugin: owner.plugin, pane: owner.pane, key: key)
            result = .object(["key": .string(key), "deleted": .bool(deleted)])
        }
        for (feed, params) in plugin.feeds where feed == PluginLocalStore.feed && params.dictionaryValue?["key"] == .string(key) { serveLocal(params) }
        Task { @MainActor [weak self] in self?.plugin.actionResult(action: action, result: result.foundation) }
    }

    /// The plugin address of this pane's own package and entry, which another server checks.
    private var address: String? {
        guard case let .string(package)? = plugin.context["plugin"], case let .string(entry)? = plugin.context["plugin_pane"] else { return nil }
        return "plugin:\(package)/\(entry)"
    }

    private func serveServers(_ params: JSONValue) {
        let value = servers()
        serversServed = value
        Task { @MainActor [weak self] in
            self?.plugin.feedUpdate(feed: Self.serversFeed, params: params.foundation, value: value.foundation, patch: nil)
        }
    }

    /// The phone's server list changed: each reader of `wheel.servers` gets it, when it differs from the last.
    public func serversChanged() {
        let readers = plugin.feeds.filter { $0.0 == Self.serversFeed }
        guard !readers.isEmpty, servers() != serversServed else { return }
        for (_, params) in readers { serveServers(params) }
    }

    /// `wheel.remote {server, feed, params}`: that server's relay reads `feed` there for this pane.
    private func remoteSubscribe(_ asked: JSONValue) {
        let d = asked.dictionaryValue ?? [:]
        let server = d["server"]?.stringValue ?? "", feed = d["feed"]?.stringValue ?? ""
        let refusal: String?
        if server.isEmpty || feed.isEmpty {
            refusal = "\(Self.remote) needs params {server, feed, params}"
        } else if server == self.server {
            refusal = "\(server) is this pane's own server: read \(feed) directly"
        } else if let relay = relay(server), let address {
            relay.subscribe(link: self, address: address, feed: feed, params: d["params"] ?? .null, asked: asked)
            refusal = nil
        } else {
            refusal = "this iPhone is not connected to a server \(server)"
        }
        guard let refusal else { return }
        Task { @MainActor [weak self] in self?.plugin.feedFailed(feed: Self.remote, params: asked.foundation, message: refusal) }
    }

    /// `wheel.remote {server, action, args}`: that server's relay invokes `action` there for this pane.
    /// `wheel.show {pane, server?}`: this device shows `pane` of `server` (a `wheel.servers` key; the pane's own server
    /// when absent). The script gets `{pane, server}`, or why it could not, after its `update` returns.
    private func showPaneAction(_ args: JSONValue) {
        let d = args.dictionaryValue ?? [:]
        let target = d["pane"]?.stringValue ?? ""
        let server = d["server"]?.stringValue.flatMap { $0.isEmpty ? nil : $0 } ?? self.server
        let refusal = target.isEmpty ? "\(Self.showPane) needs args {pane, server?}" : reveal(server, target)
        Task { @MainActor [weak self] in
            if let refusal {
                self?.plugin.actionFailed(action: Self.showPane, message: refusal)
            } else {
                self?.plugin.actionResult(action: Self.showPane, result: ["pane": target, "server": server])
            }
        }
    }

    private func remoteAction(_ args: JSONValue) {
        let d = args.dictionaryValue ?? [:]
        let server = d["server"]?.stringValue ?? "", action = d["action"]?.stringValue ?? ""
        let refusal: String?
        if server.isEmpty || action.isEmpty {
            refusal = "\(Self.remote) needs args {server, action, args}"
        } else if server == self.server {
            refusal = "\(server) is this pane's own server: invoke \(action) directly"
        } else if let relay = relay(server), let address {
            refusal = relay.action(link: self, address: address, action: action, args: d["args"] ?? .null)
        } else {
            refusal = "this iPhone is not connected to a server \(server)"
        }
        if let refusal { plugin.actionFailedLater(action: Self.remote, message: refusal) }
    }

    /// A value or change of a feed this pane reads on another server.
    func remoteFeed(asked: JSONValue, value: JSONValue?, patch: JSONValue?, stale: Bool) {
        guard plugin.feeds.contains(where: { $0.0 == Self.remote && $0.1 == asked }) else { return }
        plugin.feedUpdate(feed: Self.remote, params: asked.foundation, value: value?.foundation, patch: patch?.foundation, stale: stale)
    }

    /// The other server refused a feed this pane reads there.
    func remoteFailed(asked: JSONValue, message: String) {
        plugin.feedFailed(feed: Self.remote, params: asked.foundation, message: message)
    }

    /// The answer to an action this pane invoked on another server.
    func remoteResult(_ result: Result<JSONValue, RemoteError>) {
        switch result {
        case let .success(value): plugin.actionResult(action: Self.remote, result: value.foundation)
        case let .failure(error): plugin.actionFailed(action: Self.remote, message: error.message)
        }
    }

    private func subscribe(_ feed: String, _ params: JSONValue) {
        let req = nextReq()
        pending[req] = .feed(feed, params)
        send(.feedSubscribe(req: req, pane: pane, feed: feed, params: params))
    }

    /// Take one wheeld message; true when it was for this pane.
    @discardableResult
    public func handle(_ msg: ServerMsg) -> Bool {
        switch msg {
        case let .paneReload(pane):
            // `wheel pane reload`: the script runs again from the top, with no state kept.
            guard pane == self.pane else { return false }
            plugin.restart()
            let req = nextReq()
            pending[req] = .source
            send(.pluginSource(req: req, pane: pane))
        case let .pluginSource(req, pane, package, packagePane, chunk, source, modules):
            guard pane == self.pane else { return false }
            if let req { pending[req] = nil }
            // Sent for what the pane showed before it came to run this plugin pane.
            guard plugin.context["plugin"] == .string(package), plugin.context["plugin_pane"] == .string(packagePane) else { return true }
            plugin.load(source: source, modules: modules, chunk: chunk)
        case let .feedUpdate(req, pane, feed, params, value, patch, stale):
            guard pane == self.pane else { return false }
            if let req { pending[req] = nil }
            plugin.feedUpdate(feed: feed, params: params.foundation, value: value?.foundation, patch: patch?.foundation, stale: stale)
        case let .pluginAction(req, pane, action, result):
            guard pane == self.pane, case .action? = pending.removeValue(forKey: req) else { return false }
            plugin.actionResult(action: action, result: result.foundation)
        case let .ok(req):
            guard pending.removeValue(forKey: req) != nil else { return false }
        case let .error(req, _, message):
            guard let req, let step = pending.removeValue(forKey: req) else { return false }
            switch step {
            case .source: plugin.fail(message: message)
            case let .feed(feed, params): plugin.feedFailed(feed: feed, params: params.foundation, message: message)
            case let .action(name): plugin.actionFailed(action: name, message: message)
            case .unsubscribe: break
            }
        default: return false
        }
        return true
    }
}
