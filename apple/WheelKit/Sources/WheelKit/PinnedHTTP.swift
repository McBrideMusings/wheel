import Foundation
import Network
import Security
import Synchronization

/// One HTTP/1.1 response read off a byte stream: its head, then its body as framed by
/// `Content-Length`, chunked encoding, or the end of the connection.
public struct HTTPResponseReader: Sendable {
    public enum Event: Equatable, Sendable {
        case head(status: Int, headers: [String: String])
        case body(Data)
        case end
    }

    public struct Malformed: Error, Equatable, LocalizedError {
        public let reason: String
        public var errorDescription: String? { "The Mac sent a malformed HTTP response (\(reason))" }
    }

    private enum Phase {
        case head
        case fixed(remaining: Int)
        case chunkSize
        case chunkData(remaining: Int)
        case chunkEnd
        case trailers
        case untilClose
        case done
    }

    private var phase = Phase.head
    private var buffer = Data()
    private let bodyless: Bool

    /// Whether the connection can carry another request once this response ends: an HTTP/1.1
    /// response framed by its length or chunks, with no `Connection: close`.
    public private(set) var keepsConnection = false

    /// `bodyless` for the answer to a `HEAD` request, which ends at its head whatever it says.
    public init(bodyless: Bool = false) { self.bodyless = bodyless }

    private static let crlf = Data("\r\n".utf8)
    private static let blankLine = Data("\r\n\r\n".utf8)

    /// Takes the next bytes off the connection and returns what they complete.
    public mutating func feed(_ data: Data) throws -> [Event] {
        buffer.append(data)
        var events: [Event] = []
        while try step(&events) {}
        return events
    }

    /// The connection ended: a body framed by that is now whole; any other framing is cut short.
    public mutating func finish() throws -> [Event] {
        switch phase {
        case .done: return []
        case .untilClose:
            phase = .done
            return [.end]
        case .head: throw Malformed(reason: "the connection ended before a response head")
        default: throw Malformed(reason: "the connection ended before the body was complete")
        }
    }

    private mutating func step(_ events: inout [Event]) throws -> Bool {
        switch phase {
        case .head:
            guard let end = buffer.range(of: Self.blankLine) else { return false }
            let text = String(decoding: buffer[buffer.startIndex..<end.lowerBound], as: UTF8.self)
            buffer.removeSubrange(buffer.startIndex..<end.upperBound)
            let (version, status, headers) = try Self.parseHead(text)
            events.append(.head(status: status, headers: headers))
            let lowered = Dictionary(headers.map { ($0.key.lowercased(), $0.value) }, uniquingKeysWith: { $1 })
            let closes = lowered["connection"]?.lowercased().split(separator: ",")
                .contains { $0.trimmingCharacters(in: .whitespaces) == "close" } ?? false
            keepsConnection = version == "HTTP/1.1" && !closes
            if status >= 100 && status < 200 && status != 101 {
                // An interim response (100 Continue, 103 Early Hints) precedes the real one.
                phase = .head
                events.removeLast()
            } else if bodyless || status < 200 || status == 204 || status == 304 {
                phase = .done
                events.append(.end)
            } else if lowered["transfer-encoding"]?.lowercased().contains("chunked") == true {
                phase = .chunkSize
            } else if let length = lowered["content-length"] {
                guard let count = Int(length.trimmingCharacters(in: .whitespaces)), count >= 0 else {
                    throw Malformed(reason: "Content-Length \(length)")
                }
                if count == 0 {
                    phase = .done
                    events.append(.end)
                } else {
                    phase = .fixed(remaining: count)
                }
            } else {
                keepsConnection = false
                phase = .untilClose
            }
            return true
        case let .fixed(remaining):
            guard !buffer.isEmpty else { return false }
            let take = min(remaining, buffer.count)
            events.append(.body(Data(buffer.prefix(take))))
            buffer.removeFirst(take)
            if take == remaining {
                phase = .done
                events.append(.end)
            } else {
                phase = .fixed(remaining: remaining - take)
            }
            return true
        case .chunkSize:
            guard let line = buffer.range(of: Self.crlf) else { return false }
            let text = String(decoding: buffer[buffer.startIndex..<line.lowerBound], as: UTF8.self)
            buffer.removeSubrange(buffer.startIndex..<line.upperBound)
            let size = text.split(separator: ";", maxSplits: 1).first.map { $0.trimmingCharacters(in: .whitespaces) } ?? ""
            guard let count = Int(size, radix: 16), count >= 0 else { throw Malformed(reason: "chunk size \(text)") }
            phase = count == 0 ? .trailers : .chunkData(remaining: count)
            return true
        case let .chunkData(remaining):
            guard !buffer.isEmpty else { return false }
            let take = min(remaining, buffer.count)
            events.append(.body(Data(buffer.prefix(take))))
            buffer.removeFirst(take)
            phase = take == remaining ? .chunkEnd : .chunkData(remaining: remaining - take)
            return true
        case .chunkEnd:
            guard buffer.count >= 2 else { return false }
            guard buffer.prefix(2) == Self.crlf else { throw Malformed(reason: "no CRLF after a chunk") }
            buffer.removeFirst(2)
            phase = .chunkSize
            return true
        case .trailers:
            guard let line = buffer.range(of: Self.crlf) else { return false }
            let empty = line.lowerBound == buffer.startIndex
            buffer.removeSubrange(buffer.startIndex..<line.upperBound)
            if empty {
                phase = .done
                events.append(.end)
            }
            return true
        case .untilClose:
            guard !buffer.isEmpty else { return false }
            events.append(.body(buffer))
            buffer.removeAll()
            return false
        case .done:
            buffer.removeAll()
            return false
        }
    }

    private static func parseHead(_ text: String) throws -> (String, Int, [String: String]) {
        var lines = text.components(separatedBy: "\r\n")
        let first = lines.removeFirst()
        let parts = first.split(separator: " ", maxSplits: 2)
        guard let proto = parts.first, proto.hasPrefix("HTTP/"), let code = parts.dropFirst().first, let status = Int(code) else {
            throw Malformed(reason: "status line \(first)")
        }
        var headers: [String: String] = [:]
        for line in lines {
            guard let colon = line.firstIndex(of: ":") else { throw Malformed(reason: "header line \(line)") }
            let name = String(line[line.startIndex..<colon])
            let value = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
            if let held = headers.first(where: { $0.key.lowercased() == name.lowercased() }) {
                headers[held.key] = held.value + ", " + value
            } else {
                headers[name] = value
            }
        }
        return (String(proto), status, headers)
    }
}

/// The head of a response from `PinnedHTTP`.
public struct PinnedHTTPHead: Sendable {
    public let status: Int
    public let headers: [String: String]
}

/// An HTTPS client for the paired Mac that trusts exactly the certificate the pairing names.
/// URLSession `https://` is subject to App Transport Security, which refuses any non-loopback
/// address with a self-signed certificate (reported as -1200); a Network.framework connection is
/// not, and its verify block makes the fingerprint comparison the whole trust check. Requests to one
/// server share its `PinnedPool`, which keeps each connection for the next request.
public final class PinnedHTTP: Sendable {
    private let pairing: Pairing
    private let onMismatch: @Sendable () -> Void

    public init(pairing: Pairing, onMismatch: @escaping @Sendable () -> Void) {
        self.pairing = pairing
        self.onMismatch = onMismatch
    }

    public var pinnedTo: Pairing { pairing }

    /// Sends `request` and returns the response's head once it arrives, with its body as the
    /// connection delivers it. Cancelling the consuming task closes the connection. `sent` is told
    /// how many bytes of the request body have gone out, after each slice of `bodySlice` bytes.
    /// `lasting` is for a response that stays open (an event stream): it gets a connection of its
    /// own outside the pool, closed when it ends, so it never holds a place other requests wait for.
    public func open(
        _ request: URLRequest,
        lasting: Bool = false,
        sent: (@Sendable (Int) -> Void)? = nil
    ) async throws -> (head: PinnedHTTPHead, body: AsyncThrowingStream<Data, Error>) {
        guard let url = request.url, let host = url.host() else { throw URLError(.badURL) }
        let pool = PinnedPool.for(host: host, port: url.port ?? 443, pairing: pairing)
        let call = PinnedHTTPCall(request: request, pool: pool, lasting: lasting, onMismatch: onMismatch, sent: sent)
        return try await withTaskCancellationHandler {
            try await call.start()
        } onCancel: {
            call.cancel()
        }
    }
}

/// The head of a request `PinnedHTTP` writes.
enum PinnedHTTPCallHead {
    /// The request line and headers as they go on the wire, the body's length included: the
    /// identity encoding keeps the body readable as sent. `closing` asks the server to close the
    /// connection after its answer; without it HTTP/1.1 keeps the connection for the next request.
    static func of(_ request: URLRequest, closing: Bool = false) -> Data? {
        guard let url = request.url, let host = url.host() else { return nil }
        let path = url.path(percentEncoded: true)
        var target = path.isEmpty ? "/" : path
        if let query = url.query(percentEncoded: true) { target += "?" + query }
        let body = request.httpBody ?? Data()
        var lines = ["\(request.httpMethod ?? "GET") \(target) HTTP/1.1"]
        lines.append("Host: " + (url.port.map { "\(host):\($0)" } ?? host))
        if closing { lines.append("Connection: close") }
        lines.append("Accept-Encoding: identity")
        for (name, value) in request.allHTTPHeaderFields ?? [:] {
            switch name.lowercased() {
            case "host", "connection", "accept-encoding", "content-length", "transfer-encoding": continue
            default: lines.append("\(name): \(value)")
            }
        }
        if !body.isEmpty || ["POST", "PUT", "PATCH"].contains(request.httpMethod ?? "GET") {
            lines.append("Content-Length: \(body.count)")
        }
        return Data((lines.joined(separator: "\r\n") + "\r\n\r\n").utf8)
    }
}

/// How much of a request body goes out before the next slice is queued, so a large upload reports
/// its progress as it goes and is never queued on the connection all at once.
let bodySlice = 256 << 10

/// The bookkeeping of a `PinnedPool`: how many connections it holds, which of them are idle, and the
/// requests waiting, in order, for one.
struct Leases<Connection> {
    enum Grant {
        case reuse(Connection)
        case open
        /// Close this idle connection and open a new one in its place.
        case replace(Connection)
        case wait
    }

    /// Who a connection that came back, or a place that freed, goes to.
    enum Handoff {
        case none
        case reuse(UInt64, Connection)
        case open(UInt64)
        case replace(UInt64, Connection)
    }

    let limit: Int
    private(set) var idle: [Connection] = []
    /// Connections held: idle, opening, or answering a request.
    private(set) var held = 0
    private var waiting: [(id: UInt64, fresh: Bool)] = []

    init(limit: Int) { self.limit = limit }

    /// Request `id` asks for a connection. `fresh` asks for one no request has used, for a request
    /// that must not be sent twice.
    mutating func ask(_ id: UInt64, fresh: Bool) -> Grant {
        if !fresh, let last = idle.popLast() { return .reuse(last) }
        if held < limit {
            held += 1
            return .open
        }
        if fresh, !idle.isEmpty { return .replace(idle.removeFirst()) }
        waiting.append((id, fresh))
        return .wait
    }

    /// A leased connection answered its request and can carry another.
    mutating func giveBack(_ connection: Connection) -> Handoff {
        guard !waiting.isEmpty else {
            idle.append(connection)
            return .none
        }
        let next = waiting.removeFirst()
        return next.fresh ? .replace(next.id, connection) : .reuse(next.id, connection)
    }

    /// A leased or opening connection closed.
    mutating func closed() -> Handoff {
        guard !waiting.isEmpty else {
            held -= 1
            return .none
        }
        return .open(waiting.removeFirst().id)
    }

    /// The idle connection `match` picks closed or expired; false when no idle one matches.
    mutating func dropIdle(where match: (Connection) -> Bool) -> Bool {
        guard let at = idle.firstIndex(where: match) else { return false }
        idle.remove(at: at)
        held -= 1
        return true
    }

    /// Request `id` stopped waiting.
    mutating func forget(_ id: UInt64) {
        waiting.removeAll { $0.id == id }
    }
}

/// The connections to one pinned server, shared by every `PinnedHTTP` for it. The server refuses a
/// client address its 16th open connection (`MAX_PER_PEER` in `daemon/src/remote.rs`) and a page
/// asks for many files at once, so at most `limit` connections are held and further requests wait
/// their turn; each connection is kept after its response for the next request, and closed once it
/// has sat idle for `idleFor`. Every field, connection and call of the pool is touched only on `queue`.
final class PinnedPool: @unchecked Sendable {
    static let limit = 4
    static let idleFor: DispatchTimeInterval = .seconds(30)

    enum Lease {
        case reused(NWConnection)
        case opened(NWConnection)
    }

    private struct Waiter {
        let give: (Lease) -> Void
        let onMismatch: @Sendable () -> Void
    }

    let queue = DispatchQueue(label: "wheel.pinned-http")
    private let host: NWEndpoint.Host
    private let port: NWEndpoint.Port
    private let pairing: Pairing
    private var leases = Leases<NWConnection>(limit: PinnedPool.limit)
    private var waiters: [UInt64: Waiter] = [:]
    private var serial: UInt64 = 0
    /// Each idle connection's turn at idling, so a timer set for an earlier turn leaves it alone.
    private var idleTurn: [ObjectIdentifier: UInt64] = [:]

    private static let pools = Mutex<[String: PinnedPool]>([:])

    /// The pool for `host`:`port` pinned to `pairing`'s certificate.
    static func `for`(host: String, port: Int, pairing: Pairing) -> PinnedPool {
        pools.withLock { pools in
            let key = "\(host) \(port) \(pairing.certSha256)"
            if let pool = pools[key] { return pool }
            let pool = PinnedPool(host: host, port: port, pairing: pairing)
            pools[key] = pool
            return pool
        }
    }

    private init(host: String, port: Int, pairing: Pairing) {
        self.host = NWEndpoint.Host(host)
        self.port = NWEndpoint.Port(rawValue: UInt16(clamping: port)) ?? .https
        self.pairing = pairing
    }

    /// Hands `give` a connection now or once one is free, and returns the request's id for `forget`.
    func lease(fresh: Bool, onMismatch: @escaping @Sendable () -> Void, _ give: @escaping (Lease) -> Void) -> UInt64 {
        serial += 1
        let id = serial
        switch leases.ask(id, fresh: fresh) {
        case let .reuse(connection): give(.reused(taken(connection)))
        case .open: give(.opened(make(onMismatch)))
        case let .replace(connection):
            taken(connection).cancel()
            give(.opened(make(onMismatch)))
        case .wait: waiters[id] = Waiter(give: give, onMismatch: onMismatch)
        }
        return id
    }

    /// A request that waited is gone.
    func forget(_ id: UInt64) {
        waiters[id] = nil
        leases.forget(id)
    }

    /// A leased connection answered its request and can carry another.
    func giveBack(_ connection: NWConnection) {
        let handoff = leases.giveBack(connection)
        if case .none = handoff { idle(connection) } else { hand(handoff) }
    }

    /// A connection `lease` gave out closed.
    func closed() {
        hand(leases.closed())
    }

    /// A new connection, not yet started, whose certificate must be the pinned one.
    func make(_ onMismatch: @escaping @Sendable () -> Void) -> NWConnection {
        let tls = NWProtocolTLS.Options()
        let pairing = pairing
        sec_protocol_options_set_verify_block(tls.securityProtocolOptions, { _, trust, complete in
            let ref = sec_trust_copy_ref(trust).takeRetainedValue()
            let leaf = (SecTrustCopyCertificateChain(ref) as? [SecCertificate])?.first
            let pinned = leaf.map { pairing.pins(certificate: SecCertificateCopyData($0) as Data) } ?? false
            if !pinned { onMismatch() }
            complete(pinned)
        }, queue)
        return NWConnection(host: host, port: port, using: NWParameters(tls: tls))
    }

    private func hand(_ handoff: Leases<NWConnection>.Handoff) {
        switch handoff {
        case .none: break
        case let .reuse(id, connection):
            guard let waiter = waiters.removeValue(forKey: id) else { return giveBack(connection) }
            waiter.give(.reused(connection))
        case let .open(id):
            guard let waiter = waiters.removeValue(forKey: id) else { return closed() }
            waiter.give(.opened(make(waiter.onMismatch)))
        case let .replace(id, connection):
            connection.cancel()
            guard let waiter = waiters.removeValue(forKey: id) else { return closed() }
            waiter.give(.opened(make(waiter.onMismatch)))
        }
    }

    /// `connection` waits for its next request: it leaves the pool when it fails, or after `idleFor`.
    private func idle(_ connection: NWConnection) {
        let key = ObjectIdentifier(connection)
        serial += 1
        let turn = serial
        idleTurn[key] = turn
        connection.stateUpdateHandler = { [self, weak connection] state in
            switch state {
            case .failed, .cancelled: if let connection { dropIdle(connection) }
            default: break
            }
        }
        queue.asyncAfter(deadline: .now() + Self.idleFor) { [self, weak connection] in
            guard let connection, idleTurn[key] == turn else { return }
            dropIdle(connection)
        }
    }

    private func dropIdle(_ connection: NWConnection) {
        guard leases.dropIdle(where: { $0 === connection }) else { return }
        idleTurn[ObjectIdentifier(connection)] = nil
        connection.stateUpdateHandler = nil
        connection.cancel()
    }

    /// An idle connection goes back to work.
    private func taken(_ connection: NWConnection) -> NWConnection {
        idleTurn[ObjectIdentifier(connection)] = nil
        connection.stateUpdateHandler = nil
        return connection
    }
}

/// One request, on a connection its pool lends it (or one of its own when `lasting`). Every
/// mutable field is touched only on the pool's `queue`.
private final class PinnedHTTPCall: @unchecked Sendable {
    private let request: URLRequest
    private let sent: (@Sendable (Int) -> Void)?
    private let pool: PinnedPool
    private let lasting: Bool
    private let onMismatch: @Sendable () -> Void
    private var queue: DispatchQueue { pool.queue }
    private var connection: NWConnection?
    /// The connection counts against the pool's limit and goes back to it.
    private var pooled = false
    /// The connection carried an earlier request.
    private var reused = false
    /// The request was sent again on a new connection after a reused one failed.
    private var retried = false
    /// The request went out on the current connection.
    private var requested = false
    /// A byte of the response arrived on the current connection.
    private var answered = false
    /// The whole request body went out on the current connection.
    private var bodyGone = false
    private var waitingID: UInt64?
    private var reader = HTTPResponseReader()
    private var headContinuation: CheckedContinuation<PinnedHTTPHead, Error>?
    private var bodyContinuation: AsyncThrowingStream<Data, Error>.Continuation?
    private var finished = false

    init(request: URLRequest, pool: PinnedPool, lasting: Bool, onMismatch: @escaping @Sendable () -> Void, sent: (@Sendable (Int) -> Void)?) {
        self.request = request
        self.sent = sent
        self.pool = pool
        self.lasting = lasting
        self.onMismatch = onMismatch
    }

    private var method: String { request.httpMethod ?? "GET" }

    /// A request the server may receive twice to no harm (RFC 9110 §9.2.2), so it may ride a kept
    /// connection and be sent again when that connection turns out closed.
    private var idempotent: Bool { ["GET", "HEAD", "OPTIONS", "PUT", "DELETE"].contains(method) }

    func start() async throws -> (head: PinnedHTTPHead, body: AsyncThrowingStream<Data, Error>) {
        let body = AsyncThrowingStream<Data, Error> { continuation in
            queue.sync { bodyContinuation = continuation }
            continuation.onTermination = { [self] _ in cancel() }
        }
        let head = try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<PinnedHTTPHead, Error>) in
            queue.async { [self] in
                if finished {
                    continuation.resume(throwing: URLError(.cancelled))
                    return
                }
                headContinuation = continuation
                lease()
            }
        }
        return (head, body)
    }

    func cancel() {
        queue.async { [self] in conclude(URLError(.cancelled)) }
    }

    private func lease() {
        if lasting {
            use(pool.make(onMismatch), reused: false)
            return
        }
        let id = pool.lease(fresh: !idempotent || retried, onMismatch: onMismatch) { [self] lease in
            waitingID = nil
            pooled = true
            switch lease {
            case let .reused(connection): use(connection, reused: true)
            case let .opened(connection): use(connection, reused: false)
            }
        }
        if !pooled { waitingID = id }
    }

    private func use(_ connection: NWConnection, reused: Bool) {
        self.connection = connection
        self.reused = reused
        requested = false
        answered = false
        bodyGone = false
        reader = HTTPResponseReader(bodyless: method == "HEAD")
        // The handlers hold the call until `release` takes them off the connection.
        connection.stateUpdateHandler = { [self] state in
            guard self.connection === connection else { return }
            switch state {
            case .ready: send()
            case let .failed(error): fail(error)
            case let .waiting(error): waiting(error, on: connection)
            default: break
            }
        }
        if reused { send() } else { connection.start(queue: queue) }
    }

    /// Send the head, then the body, and read the answer.
    private func send() {
        guard !finished, !requested, let connection else { return }
        guard let head = PinnedHTTPCallHead.of(request, closing: !pooled) else {
            conclude(URLError(.badURL))
            return
        }
        requested = true
        let body = request.httpBody ?? Data()
        connection.send(content: head, completion: .contentProcessed { [self] error in
            guard self.connection === connection else { return }
            if let error { fail(error) } else { send(body, from: 0, on: connection) }
        })
        receive(on: connection)
    }

    /// Send `body` from `offset` one slice at a time, each queued once the one before it has gone.
    private func send(_ body: Data, from offset: Int, on connection: NWConnection) {
        guard !finished, self.connection === connection else { return }
        guard offset < body.count else {
            bodyGone = true
            return
        }
        let end = min(offset + bodySlice, body.count)
        connection.send(content: body.subdata(in: offset..<end), completion: .contentProcessed { [self] error in
            guard self.connection === connection else { return }
            if let error { fail(error); return }
            sent?(end)
            send(body, from: end, on: connection)
        })
    }

    private func receive(on connection: NWConnection) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 1 << 16) { [self] data, _, complete, error in
            guard !finished, self.connection === connection else { return }
            if let error { fail(error); return }
            var ended = false
            do {
                var events: [HTTPResponseReader.Event] = []
                if let data, !data.isEmpty {
                    answered = true
                    events += try reader.feed(data)
                }
                if complete, !events.contains(.end) { events += try reader.finish() }
                for event in events { ended = deliver(event) || ended }
            } catch {
                fail(error)
                return
            }
            if ended {
                // A connection the server closed with its answer, or one still sending a body the
                // server answered before reading, is not kept.
                conclude(nil, keep: reader.keepsConnection && !complete && bodyGone)
            } else if complete {
                conclude(nil)
            } else {
                receive(on: connection)
            }
        }
    }

    /// Passes `event` on; true at the end of the response.
    private func deliver(_ event: HTTPResponseReader.Event) -> Bool {
        switch event {
        case let .head(status, headers):
            headContinuation?.resume(returning: PinnedHTTPHead(status: status, headers: headers))
            headContinuation = nil
            return false
        case let .body(data):
            bodyContinuation?.yield(data)
            return false
        case .end:
            return true
        }
    }

    /// A kept connection the server closed while it sat idle fails before a byte of the answer:
    /// the request goes again once, on a new connection.
    private func fail(_ error: Error) {
        guard !finished else { return }
        if reused, !answered, !retried {
            retried = true
            release(keep: false)
            lease()
            return
        }
        conclude(error)
    }

    /// A connection waits while the network is down or the Local Network prompt is open, and
    /// recovers on its own; one still waiting after ten seconds counts as unreachable.
    private func waiting(_ error: NWError, on connection: NWConnection) {
        queue.asyncAfter(deadline: .now() + 10) { [self] in
            guard !finished, self.connection === connection, connection.state != .ready else { return }
            conclude(error)
        }
    }

    /// Lets go of the connection: back to the pool to carry another request when `keep`, else closed.
    private func release(keep: Bool) {
        guard let connection else { return }
        self.connection = nil
        connection.stateUpdateHandler = nil
        if keep, pooled {
            pool.giveBack(connection)
        } else {
            connection.cancel()
            if pooled { pool.closed() }
        }
        pooled = false
    }

    private func conclude(_ error: Error?, keep: Bool = false) {
        guard !finished else { return }
        finished = true
        if let waitingID {
            pool.forget(waitingID)
            self.waitingID = nil
        }
        release(keep: keep && error == nil)
        if let headContinuation {
            self.headContinuation = nil
            headContinuation.resume(throwing: error ?? URLError(.badServerResponse))
        }
        bodyContinuation?.finish(throwing: error)
        bodyContinuation = nil
    }
}
