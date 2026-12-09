import Foundation

/// Where a client finds wheeld, and how it gets the token. The token comes from a provider the
/// app supplies: a file on the Mac running the daemon, the Keychain after pairing on iOS.
public struct DaemonEndpoint: Sendable {
    public var url: URL
    public var token: @Sendable () async throws -> String
    /// Set while the token is a pairing code's one-time token: the device's name, sent with it so
    /// the daemon can spend the token and answer with the device's own credential (ADR-0015).
    public var pairingAs: String?

    public init(url: URL, token: @escaping @Sendable () async throws -> String, pairingAs: String? = nil) {
        self.url = url
        self.token = token
        self.pairingAs = pairingAs
    }

    /// Whether the daemon's address is a loopback one: `localhost`, `::1` or an IPv4 address in
    /// 127.0.0.0/8. A file page names a path on the daemon's machine, so only a loopback daemon's
    /// file pages are files this client has; any other address counts as another machine.
    public var isLoopback: Bool {
        guard let host = url.host(percentEncoded: false)?.lowercased() else { return false }
        if host == "localhost" || host == "::1" { return true }
        let octets = host.split(separator: ".", omittingEmptySubsequences: false)
        return octets.count == 4 && octets.allSatisfy { UInt8($0) != nil } && octets.first == "127"
    }

    /// A token read from a file, as the daemon writes it.
    public static func tokenFile(_ file: URL) -> @Sendable () async throws -> String {
        { try String(contentsOf: file, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines) }
    }
}

/// The part of a WebSocket task `DaemonClient` uses, so a test can stand in a fake for the network.
public protocol DaemonSocket: AnyObject, Sendable {
    var maximumMessageSize: Int { get set }
    func resume()
    func send(_ message: URLSessionWebSocketTask.Message, completionHandler: @escaping @Sendable (Error?) -> Void)
    func receive(completionHandler: @escaping @Sendable (Result<URLSessionWebSocketTask.Message, Error>) -> Void)
    func cancel(with closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?)
    /// Sends a WebSocket ping; `pong` runs when the other end answers it, and never when it fails.
    func ping(_ pong: @escaping @Sendable () -> Void)
    /// The bytes received and sent for the first time (no retransmissions) since the last call.
    func traffic(_ done: @escaping @Sendable (_ received: Int, _ sent: Int) -> Void)
}

/// One WebSocket connection to wheeld that reconnects on its own. Every event arrives on the main
/// actor through `onMessage`; `onConnect` runs after each successful (re)connect, which is where a
/// client re-attaches to what it shows.
@MainActor
public final class DaemonClient {
    public enum Connection: Equatable, Sendable {
        case connecting
        case connected
        case unreachable(String)
    }

    public private(set) var connection: Connection = .connecting {
        didSet { if connection != oldValue { onConnection?(connection) } }
    }
    /// What the connected wheeld offers, from the status that brought the connection up and every
    /// status since; `.none` while not connected. `send` sends only ops it lists (ADR-0050).
    public private(set) var offer: ServerOffer = .none
    public var onMessage: ((ServerMsg) -> Void)?
    /// Runs after each successful (re)connect with the daemon's status at that moment.
    public var onConnect: ((ServerMsg) -> Void)?
    public var onConnection: ((Connection) -> Void)?
    /// Runs when the daemon refused the credential at the handshake twice in a row. The client
    /// has stopped retrying by then; only a new endpoint (a fresh pairing) gets a different answer.
    public var onRefused: (() -> Void)?
    public var log: ((String) -> Void)?
    /// The app's log file, whose lines this client sends to wheeld while connected.
    public var appLog: AppLog? {
        didSet {
            appLog?.onWrite = { [weak self] in Task { @MainActor in self?.logsWritten() } }
            shipLogs()
        }
    }

    /// Where this client connects; a phone replaces its one-time token with the credential it is given.
    public var endpoint: DaemonEndpoint
    private let makeSocket: (URL) -> any DaemonSocket
    private let retryDelay: Duration
    private var task: (any DaemonSocket)?
    private var nextReq: UInt64 = 0
    private var generation = 0
    /// The `log` request wheeld has not answered yet, and where the log stands once it does.
    private var logInFlight: (req: UInt64, end: AppLog.Position)?
    /// A batch is being read off the log's queue.
    private var logReading = false
    private var logShipQueued = false
    /// How long a written line waits for others before the batch goes out.
    private let logBatchDelay: Duration
    /// Refused handshakes in a row since the last connection; 0 after any other outcome.
    public private(set) var refusals = 0
    /// Set when wheeld refused a batch; nothing more is sent until the next connection, so a wheeld
    /// that refuses every batch costs one batch per connection, not a loop.
    private var logRefused = false
    /// How long a `log` request may go unanswered before it is sent again.
    private let logTimeout: Duration
    /// Waits out one `log` request's timeout.
    private let logWait: @MainActor (Duration) async -> Void
    /// Requests that timed out and were sent again, with the log position each carried: wheeld may
    /// still answer one, and that answer is as good as the answer to the resend.
    private var logExpired: [UInt64: AppLog.Position] = [:]
    /// Requests in a row that timed out; each doubles the wait for the next answer.
    private var logTimeouts = 0
    /// The furthest position wheeld has acknowledged on this connection, so a late answer never
    /// moves the saved position back.
    private var logAcked: AppLog.Position?
    /// Requests sent on this connection that wheeld has not replied to, by id, with each one's op.
    private var unanswered: [UInt64: String] = [:]
    /// Ops the client sends again on its own after a reconnect, so losing one is not reported.
    private static let resent: Set<String> = ["log", "agent_attach"]
    /// How often a connection is pinged, and how long a ping may go unanswered, with nothing else
    /// moving, before the connection counts as dead. A sleeping Mac keeps TCP open, so only an
    /// answer from wheeld itself shows it is there.
    private let pingInterval: Duration
    private let pongTimeout: Duration
    private let pingWait: @MainActor (Duration) async -> Void
    private let now: @MainActor () -> ContinuousClock.Instant
    private var pongs = 0
    /// Bytes sent on the socket within one `pongTimeout` that show a large frame (a long message) still
    /// going out ahead of the ping; a ping and its framing stay far under it. File uploads go over
    /// their own HTTP connection and are not counted.
    private static let sending = 16 << 10

    /// `makeSocket` opens the socket for a URL (not yet resumed); `retryDelay` is how long a failed
    /// connection waits before the next attempt; `logTimeout` is how long a `log` request waits for
    /// its answer, and `logWait` sleeps through it; `logBatchDelay` is how long written lines gather
    /// into one batch. `pingWait` sleeps between pings and `now` times those sleeps.
    public init(endpoint: DaemonEndpoint, retryDelay: Duration = .seconds(2), logTimeout: Duration = .seconds(30), logWait: @escaping @MainActor (Duration) async -> Void = { try? await Task.sleep(for: $0) }, logBatchDelay: Duration = .seconds(1), pingInterval: Duration = .seconds(5), pongTimeout: Duration = .seconds(10), pingWait: @escaping @MainActor (Duration) async -> Void = { try? await Task.sleep(for: $0) }, now: @escaping @MainActor () -> ContinuousClock.Instant = { .now }, makeSocket: @escaping (URL) -> any DaemonSocket) {
        self.endpoint = endpoint
        self.retryDelay = retryDelay
        self.logTimeout = logTimeout
        self.logWait = logWait
        self.logBatchDelay = logBatchDelay
        self.pingInterval = pingInterval
        self.pongTimeout = pongTimeout
        self.pingWait = pingWait
        self.now = now
        self.makeSocket = makeSocket
    }

    public func start() {
        connect()
    }

    /// Closes the socket and stops reconnecting, for a client that was unpaired or whose
    /// certificate did not match.
    public func stop() {
        generation += 1
        resetLogRequests()
        unanswered = [:]
        task?.cancel(with: .goingAway, reason: nil)
        task = nil
    }

    /// A fresh request id.
    public func req() -> UInt64 {
        nextReq += 1
        return nextReq
    }

    /// Send `msg` while connected. A request that cannot go out is answered here with an `error`:
    /// while not connected, and for an op the server did not list, which is also logged as a
    /// feature that sent without asking `offer.has`.
    public func send(_ msg: ClientMsg) {
        do {
            let fields = try msg.fields()
            let op = fields["op"] as? String ?? ""
            let id = fields["req"] as? UInt64
            guard let task, connection == .connected else {
                if let id, !Self.resent.contains(op) {
                    log?("not connected: `\(op)` \(id) was not sent")
                    onMessage?(.error(req: id, term: nil, message: "Not connected to wheeld, so nothing was sent."))
                }
                return
            }
            guard offer.has(op) else {
                let message = "the running wheeld does not handle `\(op)`; restart wheeld to use it"
                log?("refused `\(op)`: wheeld did not list it, and a feature sent it without checking offer.has")
                onMessage?(.error(req: fields["req"] as? UInt64, term: nil, message: message))
                return
            }
            let text = try ClientMsg.text(fields)
            if let id, !Self.resent.contains(op) { unanswered[id] = op }
            task.send(.string(text)) { [weak self] error in
                if let error {
                    Task { @MainActor in self?.log?("send failed: \(error.localizedDescription)") }
                }
            }
        } catch {
            log?("encode failed: \(error)")
        }
    }

    /// A socket, not yet resumed, for `target` (a path and query, such as `TermStream.target`'s) on
    /// the wheeld this client is connected to, with the same credential and the same pin. Nil while
    /// not connected.
    public func socket(at target: String) async -> (any DaemonSocket)? {
        guard connection == .connected, let token = try? await endpoint.token(),
              var components = URLComponents(url: endpoint.url, resolvingAgainstBaseURL: false) else { return nil }
        let parts = target.split(separator: "?", maxSplits: 1)
        components.path = String(parts.first ?? "")
        let asked = parts.dropFirst().first.flatMap { URLComponents(string: "?" + $0)?.queryItems } ?? []
        components.queryItems = asked + [URLQueryItem(name: "token", value: token)]
        guard let url = components.url else { return nil }
        return makeSocket(url)
    }

    private func connect() {
        generation += 1
        let gen = generation
        resetLogRequests()
        logRefused = false
        connection = .connecting
        Task { @MainActor in
            let token: String
            do {
                token = try await endpoint.token()
            } catch {
                fail(gen, "no daemon token: \(error.localizedDescription)")
                return
            }
            guard gen == generation else { return }
            guard var components = URLComponents(url: endpoint.url, resolvingAgainstBaseURL: false) else {
                fail(gen, "bad daemon address \(endpoint.url)")
                return
            }
            if let name = endpoint.pairingAs {
                components.queryItems = [URLQueryItem(name: "pair", value: token), URLQueryItem(name: "name", value: name)]
            } else {
                components.queryItems = [URLQueryItem(name: "token", value: token)]
            }
            guard let socketURL = components.url else {
                fail(gen, "bad daemon address \(endpoint.url)")
                return
            }
            let task = makeSocket(socketURL)
            task.maximumMessageSize = 64 << 20
            self.task = task
            task.resume()
            // The first status reply proves the socket and token are good.
            let probe = req()
            do {
                task.send(.string(try ClientMsg.status(req: probe).json())) { _ in }
            } catch {
                fail(gen, "encode failed: \(error)")
                return
            }
            receive(task, gen: gen, probe: probe)
            watch(task, gen: gen)
        }
    }

    /// Pings `socket` for as long as it is the connection, the status probe included, and fails it
    /// when a ping goes unanswered with no data moving either way.
    private func watch(_ socket: any DaemonSocket, gen: Int) {
        Task { @MainActor [weak self, pingWait, pingInterval, pongTimeout] in
            while true {
                await pingWait(pingInterval)
                guard let self, gen == generation else { return }
                let before = pongs
                _ = await traffic(of: socket)
                ping(socket)
                while pongs == before {
                    let start = now()
                    await pingWait(pongTimeout)
                    guard gen == generation else { return }
                    if pongs != before { break }
                    let moved = await traffic(of: socket)
                    guard gen == generation else { return }
                    if pongs != before { break }
                    // A reply too big to have finished arriving, or a large frame still going out, holds the pong back.
                    if moved.received > 0 || moved.sent >= Self.sending { continue }
                    // The app was suspended through the wait: the answer had no chance to be read.
                    if now() - start > pongTimeout * 2 { ping(socket); continue }
                    log?("no pong in \(pongTimeout), received \(moved.received) and sent \(moved.sent) bytes meanwhile")
                    fail(gen, "wheeld stopped answering")
                    return
                }
            }
        }
    }

    private func ping(_ socket: any DaemonSocket) {
        socket.ping { [weak self] in Task { @MainActor in self?.pongs += 1 } }
    }

    private func traffic(of socket: any DaemonSocket) async -> (received: Int, sent: Int) {
        await withCheckedContinuation { done in
            socket.traffic { done.resume(returning: ($0, $1)) }
        }
    }

    private func receive(_ task: any DaemonSocket, gen: Int, probe: UInt64) {
        task.receive { [weak self] result in
            Task { @MainActor in
                guard let self, gen == self.generation else { return }
                switch result {
                case let .failure(error):
                    let detail = error as NSError
                    self.log?("socket error: domain=\(detail.domain) code=\(detail.code)")
                    self.fail(gen, error.localizedDescription, refused: error is HandshakeRefused)
                case let .success(message):
                    if case let .string(text) = message {
                        do {
                            let reply = try Reply.decode(text)
                            let msg = reply.msg
                            if let id = reply.req { self.unanswered[id] = nil }
                            if case let .status(req, _, _, _, _, _, _, _, _, _, _, _, offer, _) = msg {
                                if let mismatch = offer.mismatch {
                                    self.fail(gen, mismatch)
                                    return
                                }
                                if self.connection == .connected || req == probe { self.offer = offer }
                            }
                            if self.connection != .connected, case let .status(req, _, _, _, _, _, _, _, _, _, _, _, _, _) = msg, req == probe {
                                self.connection = .connected
                                self.refusals = 0
                                self.log?("connected to \(self.endpoint.url.absoluteString)")
                                self.onConnect?(msg)
                                self.shipLogs()
                                self.receive(task, gen: gen, probe: probe)
                                return
                            }
                            if self.logAnswered(msg) { self.receive(task, gen: gen, probe: probe); return }
                            self.onMessage?(msg)
                        } catch {
                            self.log?("bad frame: \(error)")
                        }
                    }
                    self.receive(task, gen: gen, probe: probe)
                }
            }
        }
    }

    /// A line was written: send it within a second, with whatever else is written by then.
    private func logsWritten() {
        guard !logShipQueued else { return }
        logShipQueued = true
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: self?.logBatchDelay ?? .seconds(1))
            self?.logShipQueued = false
            self?.shipLogs()
        }
    }

    private func resetLogRequests() {
        logInFlight = nil
        logExpired = [:]
        logTimeouts = 0
        logAcked = nil
    }

    /// Sends the oldest batch wheeld has not accepted, one request at a time.
    private func shipLogs() {
        guard connection == .connected, logInFlight == nil, !logReading, !logRefused, let appLog else { return }
        logReading = true
        let gen = generation
        appLog.pending { batch in
            Task { @MainActor [weak self] in
                guard let self else { return }
                logReading = false
                guard gen == generation, connection == .connected, let batch else { return }
                let id = req()
                logInFlight = (id, batch.end)
                send(.log(req: id, client: appLog.client, inode: batch.end.inode, lines: batch.lines))
                expireLogRequest(id, end: batch.end, gen: gen)
            }
        }
    }

    /// Sends the batch again when wheeld has not answered request `id` within `logTimeout`, which
    /// doubles for each request in a row that went unanswered, up to 16 times `logTimeout`, so a wheeld that
    /// is slow is not sent the batch every `logTimeout`.
    private func expireLogRequest(_ id: UInt64, end: AppLog.Position, gen: Int) {
        let timeout = logTimeout * (1 << min(logTimeouts, 4))
        Task { @MainActor [weak self, logWait] in
            await logWait(timeout)
            guard let self, gen == generation, logInFlight?.req == id else { return }
            logInFlight = nil
            logExpired[id] = end
            logTimeouts += 1
            log?("wheeld did not answer log request \(id) in \(timeout); sending it again")
            shipLogs()
        }
    }

    /// Whether `msg` answers the `log` request in flight. Neither answer is logged on success, since
    /// that line would itself be sent.
    private func logAnswered(_ msg: ServerMsg) -> Bool {
        if case let .ok(req) = msg, let end = logExpired[req] {
            acknowledgeLog(end)
            shipLogs()
            return true
        }
        guard let inFlight = logInFlight else { return false }
        switch msg {
        case let .ok(req) where req == inFlight.req:
            logInFlight = nil
            acknowledgeLog(inFlight.end)
            shipLogs()
            return true
        case let .error(req, _, message) where req == inFlight.req:
            logInFlight = nil
            // Skip the refused batch, so the same lines are not refused on every connection and
            // the lines after them still go. Nothing more is sent on this connection.
            logRefused = true
            acknowledgeLog(inFlight.end)
            log?("wheeld refused this app's log lines and they were skipped: \(message)")
            return true
        default:
            return false
        }
    }

    /// wheeld has everything before `end`: save it, unless a later answer already saved more of the
    /// same file. Any answer ends the run of timeouts and the requests still waiting on one.
    private func acknowledgeLog(_ end: AppLog.Position) {
        logTimeouts = 0
        if let acked = logAcked, acked.inode == end.inode, end.offset <= acked.offset { return }
        logAcked = end
        // A request on another file is older than this answer, so its late answer must not count.
        logExpired = logExpired.filter { $0.value.inode == end.inode && $0.value.offset > end.offset }
        appLog?.acknowledge(end)
    }

    /// Answers every request the lost connection left waiting. wheeld may hold any of them already
    /// and run it later, so none is called undone.
    private func abandon() {
        let lost = unanswered.sorted { $0.key < $1.key }
        unanswered = [:]
        guard !lost.isEmpty else { return }
        log?("unanswered when the connection dropped: \(lost.map { "`\($0.value)` \($0.key)" }.joined(separator: ", "))")
        for (id, _) in lost {
            onMessage?(.error(req: id, term: nil, message: "wheeld stopped answering, so this may or may not have happened."))
        }
    }

    /// Marks the connection unreachable and retries after `retryDelay`. A second refused handshake
    /// in a row stops the retries and runs `onRefused` instead: the first can be a dropped
    /// connection that looks the same, and each further one counts against wheeld's wrong-token limit.
    private func fail(_ gen: Int, _ reason: String, refused: Bool = false) {
        guard gen == generation else { return }
        resetLogRequests()
        refusals = refused ? refusals + 1 : 0
        let giveUp = refusals >= 2
        if giveUp {
            log?("daemon refused the credential: \(reason)")
        } else if connection != .unreachable(reason) {
            log?("daemon unreachable: \(reason)")
        }
        task?.cancel(with: .goingAway, reason: nil)
        task = nil
        offer = .none
        connection = .unreachable(reason)
        abandon()
        if giveUp { onRefused?(); return }
        let delay = retryDelay
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: delay)
            guard let self, gen == self.generation else { return }
            self.connect()
        }
    }
}

/// A frame with the request it answers, if any, read in one parse.
private struct Reply: Decodable {
    let req: UInt64?
    let msg: ServerMsg

    private enum K: String, CodingKey { case req }

    init(from decoder: Decoder) throws {
        req = try decoder.container(keyedBy: K.self).decodeIfPresent(UInt64.self, forKey: .req)
        msg = try ServerMsg(from: decoder)
    }

    static func decode(_ text: String) throws -> Reply {
        try JSONDecoder().decode(Reply.self, from: Data(text.utf8))
    }
}
