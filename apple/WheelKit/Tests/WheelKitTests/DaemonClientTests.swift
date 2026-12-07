import Foundation
import Testing
@testable import WheelKit

/// A socket that records what the client sends and lets a test play the daemon's side.
private final class FakeSocket: DaemonSocket, @unchecked Sendable {
    let url: URL
    var maximumMessageSize = 0
    private(set) var resumed = false
    private(set) var cancelled = false
    private(set) var sent: [String] = []
    private var waiting: (@Sendable (Result<URLSessionWebSocketTask.Message, Error>) -> Void)?

    init(url: URL) { self.url = url }

    func resume() { resumed = true }
    func send(_ message: URLSessionWebSocketTask.Message, completionHandler: @escaping @Sendable (Error?) -> Void) {
        if case let .string(text) = message { sent.append(text) }
        completionHandler(nil)
    }
    func receive(completionHandler: @escaping @Sendable (Result<URLSessionWebSocketTask.Message, Error>) -> Void) {
        waiting = completionHandler
    }
    func cancel(with closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?) { cancelled = true }
    /// Whether this daemon answers pings, and the bytes `traffic` reports moving.
    var pongs = true
    var received = 0
    var sentBytes = 0
    private(set) var pings = 0
    func ping(_ pong: @escaping @Sendable () -> Void) {
        pings += 1
        if pongs { pong() }
    }
    func traffic(_ done: @escaping @Sendable (Int, Int) -> Void) { done(received, sentBytes) }

    /// Delivers a frame to the client's pending receive.
    func deliver(_ text: String) {
        let handler = waiting
        waiting = nil
        handler?(.success(.string(text)))
    }
    func takeReceive() -> (@Sendable (Result<URLSessionWebSocketTask.Message, Error>) -> Void)? {
        let handler = waiting
        waiting = nil
        return handler
    }
    func fail(_ message: String) {
        let handler = waiting
        waiting = nil
        handler?(.failure(NSError(domain: "fake", code: 1, userInfo: [NSLocalizedDescriptionKey: message])))
    }
}

private struct TokenError: Error {}

@MainActor
private final class Waits {
    var all: [Duration] = []
}

@MainActor
private final class Harness {
    var sockets: [FakeSocket] = []
    var connects: [ServerMsg] = []
    var messages: [ServerMsg] = []
    var states: [DaemonClient.Connection] = []
    let client: DaemonClient

    init(token: @escaping @Sendable () async throws -> String = { "tok" }, pairingAs: String? = nil, logTimeout: Duration = .seconds(30), logWait: @escaping @MainActor (Duration) async -> Void = { try? await Task.sleep(for: $0) }, pingInterval: Duration = .seconds(5), pongTimeout: Duration = .seconds(10), now: @escaping @MainActor () -> ContinuousClock.Instant = { .now }) {
        var made: ((FakeSocket) -> Void)?
        client = DaemonClient(
            endpoint: DaemonEndpoint(url: URL(string: "ws://127.0.0.1:7499/ws")!, token: token, pairingAs: pairingAs),
            retryDelay: .milliseconds(20),
            logTimeout: logTimeout,
            logWait: logWait,
            logBatchDelay: .milliseconds(5),
            pingInterval: pingInterval,
            pongTimeout: pongTimeout,
            now: now,
            makeSocket: { url in
                let socket = FakeSocket(url: url)
                made?(socket)
                return socket
            }
        )
        made = { [unowned self] in sockets.append($0) }
        client.onConnect = { [unowned self] in connects.append($0) }
        client.onMessage = { [unowned self] in messages.append($0) }
        client.onConnection = { [unowned self] in states.append($0) }
    }

    /// Waits (up to 2s) for `condition`, letting the client's tasks run.
    func until(_ condition: () -> Bool) async {
        for _ in 0..<200 where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
    }

    /// The status reply the daemon gives the probe on `socket`.
    func answerProbe(_ socket: FakeSocket, uptime: Int = 5) throws {
        let probe = try #require(socket.sent.first)
        let req = try #require(JSONSerialization.jsonObject(with: Data(probe.utf8)) as? [String: Any])["req"] as? Int
        socket.deliver(Self.status(req: req, uptime: uptime))
    }

    /// The ops the stand-in wheeld lists: what these tests send, never `push_register`.
    static let ops = #"["status","log","term_detach","pane_info"]"#

    static func status(req: Int?, uptime: Int, compat: UInt32 = ServerOffer.clientCompat) -> String {
        let r = req.map { "\"req\":\($0)," } ?? ""
        return "{\(r)\"ev\":\"status\",\"version\":\"0\",\"log_path\":\"/l\",\"uptime_secs\":\(uptime),\"compat\":\(compat),\"ops\":\(ops),\"terms\":[],\"perms\":[],\"spaces\":[],\"agents\":[]}"
    }
}

@MainActor
struct DaemonClientTests {
    @Test func connectsOnlyAfterTheProbeIsAnswered() async throws {
        let h = Harness()
        h.client.start()
        await h.until { h.sockets.first?.resumed == true && h.sockets.first?.sent.count == 1 }
        let socket = try #require(h.sockets.first)
        #expect(socket.url.absoluteString == "ws://127.0.0.1:7499/ws?token=tok")
        #expect(socket.maximumMessageSize == 64 << 20)
        // The first frame out is the status probe, and nothing is connected before its reply.
        #expect(socket.sent.first?.contains("\"op\":\"status\"") == true)
        #expect(h.client.connection == .connecting)
        #expect(h.connects.isEmpty)

        try h.answerProbe(socket)
        await h.until { h.client.connection == .connected }
        #expect(h.connects.count == 1)
        #expect(h.messages.isEmpty)
        // After the probe, frames go to onMessage, not onConnect.
        socket.deliver(#"{"ev":"perms","perms":[]}"#)
        await h.until { !h.messages.isEmpty }
        #expect(h.connects.count == 1)
        #expect(h.messages.count == 1)
    }

    /// A one-time pairing token goes up as `pair` with the device's name; once the client swaps in
    /// the credential it was handed, the next connection presents it as `token`.
    @Test func aPairingTokenIsPresentedOnceAndThenTheCredential() async throws {
        let h = Harness(pairingAs: "Test phone")
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let first = try #require(h.sockets.first)
        #expect(first.url.query == "pair=tok&name=Test%20phone")
        h.client.endpoint = DaemonEndpoint(url: first.url, token: { "credential" })
        first.fail("closed")
        await h.until { h.sockets.count == 2 }
        #expect(h.sockets[1].url.query == "token=credential")
    }

    @Test func aStatusWithAnotherReqIsNotTheProbe() async throws {
        let h = Harness()
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let socket = try #require(h.sockets.first)
        socket.deliver(Harness.status(req: 9999, uptime: 1))
        await h.until { !h.messages.isEmpty }
        #expect(h.client.connection == .connecting)
        #expect(h.connects.isEmpty)
        #expect(h.messages.count == 1)
    }

    /// A server lacking an op connects; a send of that op never reaches it and is answered here
    /// with the error naming it, while a listed op goes out.
    @Test func anOpTheServerDidNotListIsAnsweredWithAnErrorAndNotSent() async throws {
        let h = Harness()
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let socket = try #require(h.sockets.first)
        try h.answerProbe(socket)
        await h.until { h.client.connection == .connected }
        #expect(h.client.offer.has("term_detach") && !h.client.offer.has("push_register"))
        h.client.send(.pushRegister(req: 41, token: "apns"))
        #expect(socket.sent.count == 1)
        guard case let .error(req, _, message) = try #require(h.messages.last) else { Issue.record("no error"); return }
        #expect(req == 41)
        #expect(message.contains("`push_register`"))
        h.client.send(.termDetach(id: "t1"))
        #expect(socket.sent.count == 2)
    }

    /// A server at another level never connects: the client reads unreachable, saying which side
    /// is behind, and tries again.
    @Test func aServerAtAnotherLevelIsUnreachableWithTheReason() async throws {
        let h = Harness()
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let socket = try #require(h.sockets.first)
        let probe = try #require(socket.sent.first)
        let req = try #require(JSONSerialization.jsonObject(with: Data(probe.utf8)) as? [String: Any])["req"] as? Int
        socket.deliver(Harness.status(req: req, uptime: 1, compat: 0))
        await h.until { h.client.connection != .connecting }
        guard case let .unreachable(reason) = h.client.connection else { Issue.record("state \(h.client.connection)"); return }
        #expect(reason.hasPrefix("This Wheel needs a newer wheeld"))
        #expect(h.connects.isEmpty)
    }

    @Test func sendIsDroppedUntilConnected() async throws {
        let h = Harness()
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let socket = try #require(h.sockets.first)
        h.client.send(.termDetach(id: "t1"))
        #expect(socket.sent.count == 1)
        try h.answerProbe(socket)
        await h.until { h.client.connection == .connected }
        h.client.send(.termDetach(id: "t1"))
        #expect(socket.sent.count == 2)
        #expect(socket.sent.last?.contains("term_detach") == true)
    }

    /// A connected client whose pings go out every 10 ms and may go unanswered for 30 ms.
    private func pinged(now: @escaping @MainActor () -> ContinuousClock.Instant = { .now }, _ set: (FakeSocket) -> Void) async throws -> (Harness, FakeSocket) {
        let h = Harness(pingInterval: .milliseconds(10), pongTimeout: .milliseconds(30), now: now)
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let socket = try #require(h.sockets.first)
        set(socket)
        try h.answerProbe(socket)
        await h.until { h.client.connection == .connected }
        return (h, socket)
    }

    @Test func anUnansweredPingDropsTheConnectionAndAnswersWhatWasWaiting() async throws {
        let (h, socket) = try await pinged { $0.pongs = false }
        h.client.send(.paneInfo(req: 77, pane: "p1"))
        await h.until { socket.cancelled }
        #expect(h.states.contains(.unreachable("wheeld stopped answering")))
        let errors = h.messages.compactMap { if case let .error(req, _, message) = $0 { "\(req ?? 0) \(message)" } else { nil } }
        #expect(errors == ["77 wheeld stopped answering, so this may or may not have happened."])
    }

    @Test(arguments: [(true, 0, 0), (false, 1, 0), (false, 0, 64 << 10)])
    func aPongOrMovingDataKeepsTheConnection(pongs: Bool, received: Int, sent: Int) async throws {
        let (h, socket) = try await pinged { $0.pongs = pongs; $0.received = received; $0.sentBytes = sent }
        try await Task.sleep(for: .milliseconds(200))
        #expect(!socket.cancelled)
        #expect(h.client.connection == .connected)
    }

    @Test func aWaitTheAppWasSuspendedThroughPingsAgain() async throws {
        var at = ContinuousClock.now
        let (h, socket) = try await pinged(now: { at += .seconds(60); return at }) { $0.pongs = false }
        // Every reading of the clock is a minute later, so no wait is ever one the pong could be read in.
        for _ in 0 ..< 100 where socket.pings < 3 { try await Task.sleep(for: .milliseconds(10)) }
        #expect(socket.pings >= 3)
        #expect(!socket.cancelled)
        // Held to here: the client pings only while something holds it.
        #expect(h.client.connection == .connected)
    }

    @Test func aRequestMadeWhileNotConnectedIsAnsweredAtOnce() async throws {
        let h = Harness()
        h.client.send(.paneInfo(req: 9, pane: "p1"))
        guard case let .error(req, _, message)? = h.messages.first else { Issue.record("no answer"); return }
        #expect(req == 9)
        #expect(message == "Not connected to wheeld, so nothing was sent.")
    }

    @Test func aReceiveFailureMarksUnreachableAndReconnectsOnANewSocket() async throws {
        let h = Harness()
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let first = try #require(h.sockets.first)
        try h.answerProbe(first)
        await h.until { h.client.connection == .connected }

        first.fail("boom")
        await h.until { h.client.connection == .unreachable("boom") }
        #expect(first.cancelled)
        // The retry opens a second socket and probes it.
        await h.until { h.sockets.count == 2 && h.sockets[1].sent.count == 1 }
        #expect(h.sockets.count == 2)
        #expect(h.client.connection == .connecting)
        try h.answerProbe(h.sockets[1])
        await h.until { h.client.connection == .connected }
        #expect(h.connects.count == 2)
        #expect(h.states == [.connected, .unreachable("boom"), .connecting, .connected])
    }

    @Test func aRefusedHandshakeStopsRetryingAndReportsTheRefusal() async throws {
        let h = Harness()
        var refused = 0
        h.client.onRefused = { refused += 1 }
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let first = try #require(h.sockets.first)
        first.takeReceive()?(.failure(HandshakeRefused(underlying: NSError(domain: "fake", code: 53))))
        // The first refusal retries, since a dropped connection looks the same.
        await h.until { h.sockets.count == 2 && h.sockets[1].sent.count == 1 }
        #expect(refused == 0)
        h.sockets[1].takeReceive()?(.failure(HandshakeRefused(underlying: NSError(domain: "fake", code: 53))))
        await h.until { refused == 1 }
        // Several retry delays pass; no second socket opens.
        try await Task.sleep(for: .milliseconds(60))
        #expect(h.sockets.count == 2)
        #expect(refused == 1)
        guard case .unreachable = h.client.connection else { Issue.record("not unreachable"); return }
    }

    @Test func anOlderSocketsFramesAndFailureAreIgnoredAfterARestart() async throws {
        let h = Harness()
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let first = try #require(h.sockets.first)
        try h.answerProbe(first)
        await h.until { h.client.connection == .connected }

        // A second start() supersedes the first socket, whose receive is still pending.
        h.client.start()
        await h.until { h.sockets.count == 2 && h.sockets[1].sent.count == 1 }
        try h.answerProbe(h.sockets[1])
        await h.until { h.client.connection == .connected && h.connects.count == 2 }

        first.deliver(#"{"ev":"perms","perms":[]}"#)
        try await Task.sleep(for: .milliseconds(20))
        #expect(h.messages.isEmpty)
        first.fail("late")
        try await Task.sleep(for: .milliseconds(60))
        #expect(h.client.connection == .connected)
        #expect(h.sockets.count == 2)
    }

    @Test func aMissingTokenIsUnreachableAndRetries() async throws {
        actor Calls { var n = 0; func next() -> Int { n += 1; return n } }
        let calls = Calls()
        let h = Harness(token: {
            if await calls.next() == 1 { throw TokenError() }
            return "tok"
        })
        h.client.start()
        await h.until { if case .unreachable = h.client.connection { return true } else { return false } }
        guard case let .unreachable(reason) = h.client.connection else { Issue.record("not unreachable"); return }
        #expect(reason.hasPrefix("no daemon token"))
        #expect(h.sockets.isEmpty)
        // The retry reads the token again and opens a socket.
        await h.until { h.sockets.count == 1 && h.sockets[0].sent.count == 1 }
        #expect(h.sockets.count == 1)
    }

    @Test func aRestartDuringTokenReadAbandonsTheOlderAttempt() async throws {
        actor Gate {
            var waiting: [CheckedContinuation<Void, Never>] = []
            func wait() async { await withCheckedContinuation { waiting.append($0) } }
            func count() -> Int { waiting.count }
            func release() { waiting.forEach { $0.resume() }; waiting = [] }
        }
        let gate = Gate()
        let h = Harness(token: { await gate.wait(); return "tok" })
        h.client.start()
        h.client.start()
        for _ in 0..<200 where await gate.count() < 2 { try await Task.sleep(for: .milliseconds(10)) }
        await gate.release()
        await h.until { !h.sockets.isEmpty }
        try await Task.sleep(for: .milliseconds(20))
        // Two starts, two token reads, one socket: only the newest generation connects.
        #expect(h.sockets.count == 1)
    }
}

@MainActor
struct AppLogTests {
    private func tempLog(cap: UInt64 = 10 << 20) throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appending(path: "applog-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir.appending(path: "app.log")
    }

    private func logFrames(_ socket: FakeSocket) -> [[String: Any]] {
        socket.sent.compactMap { try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any] }.filter { $0["op"] as? String == "log" }
    }

    /// Lines written while wheeld is unreachable go out once it answers, and once acknowledged they
    /// are never sent again: not on the next connection, and not by the next launch.
    @Test func linesWrittenWhileDisconnectedGoOutOnceOnReconnect() async throws {
        let url = try tempLog()
        let log = AppLog(url: url, client: "iphone")
        let h = Harness()
        h.client.appLog = log
        for i in 1...5 { log.write("line \(i)\nsecond part") }
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let first = try #require(h.sockets.first)
        try h.answerProbe(first)
        await h.until { !logFrames(first).isEmpty }
        let frame = try #require(logFrames(first).first)
        #expect(frame["client"] as? String == "iphone")
        let lines = try #require(frame["lines"] as? [[String: Any]])
        #expect(lines.map { $0["msg"] as? String } == (1...5).map { "line \($0)\nsecond part" })
        #expect(lines.allSatisfy { ($0["ts_ms"] as? Int ?? 0) > 1_700_000_000_000 })
        first.deliver(#"{"ev":"ok","req":\#(frame["req"] as! Int)}"#)
        await h.until { log.pending() == nil }

        first.fail("closed")
        await h.until { h.sockets.count == 2 && h.sockets[1].sent.count == 1 }
        try h.answerProbe(h.sockets[1])
        await h.until { h.client.connection == .connected }
        log.write("line 6")
        await h.until { !logFrames(h.sockets[1]).isEmpty }
        let again = logFrames(h.sockets[1]).flatMap { $0["lines"] as? [[String: Any]] ?? [] }
        #expect(again.map { $0["msg"] as? String } == ["line 6"])
        #expect(h.messages.isEmpty)
    }

    /// The connection drops after the log frame left and before the `ok`: the batch goes again on
    /// the next connection, carrying the same file inode and the same per-line end offsets, which
    /// is what lets wheeld drop the lines it already took.
    @Test func aBatchSentAgainAfterADroppedOkCarriesTheSamePositions() async throws {
        let url = try tempLog()
        let log = AppLog(url: url, client: "mac")
        let h = Harness()
        h.client.appLog = log
        for i in 1...3 { log.write("line \(i)") }
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let first = try #require(h.sockets.first)
        try h.answerProbe(first)
        await h.until { !logFrames(first).isEmpty }
        let sent = try #require(logFrames(first).first)

        first.fail("closed")
        await h.until { h.sockets.count == 2 && h.sockets[1].sent.count == 1 }
        try h.answerProbe(h.sockets[1])
        await h.until { !logFrames(h.sockets[1]).isEmpty }
        let again = try #require(logFrames(h.sockets[1]).first)

        let ends = { (frame: [String: Any]) in (frame["lines"] as? [[String: Any]] ?? []).map { $0["end"] as? Int } }
        #expect(sent["inode"] as? Int != nil)
        #expect(again["inode"] as? Int == sent["inode"] as? Int)
        #expect(ends(sent).count == 3 && !ends(sent).contains { $0 == nil })
        #expect(ends(again) == ends(sent))
        #expect(zip(ends(sent), ends(sent).dropFirst()).allSatisfy { $0! < $1! })
    }

    /// The lines leave the device, so no URL in one keeps a password or a query, whoever logged it.
    @Test func aURLsCredentialsNeverReachTheFile() throws {
        let url = try tempLog()
        let log = AppLog(url: url, client: "mac")
        log.write("setting set logs.push_url = https://u:secret@loki.example/push in this machine's wheel.toml")
        log.write("browser pane p2 loaded \"http://127.0.0.1:7489/cb?token=abc#top\", status 200")
        let msgs = try #require(log.pending()).lines.map(\.msg)
        #expect(msgs == ["setting set logs.push_url = https://loki.example/push in this machine's wheel.toml",
                         "browser pane p2 loaded \"http://127.0.0.1:7489/cb\", status 200"])
        let file = try String(contentsOf: url, encoding: .utf8)
        #expect(!file.contains("secret") && !file.contains("token=abc"))
    }

    /// A roll before wheeld had everything sends the rest of the rolled file first, then the new one.
    @Test func linesInARolledFileStillGoOut() throws {
        let url = try tempLog()
        let log = AppLog(url: url, client: "mac", cap: 200)
        let long = String(repeating: "x", count: 60)
        for i in 1...3 { log.write("\(i) \(long)") }
        var sent: [String] = []
        while let batch = log.pending() {
            sent += batch.lines.map(\.msg)
            log.acknowledge(batch.end)
        }
        #expect(sent == (1...3).map { "\($0) \(long)" })
        #expect(AppLog(url: url, client: "mac").pending() == nil)
    }

    /// A request wheeld never answers, on a socket that stays open, goes out again after the timeout.
    @Test func anUnansweredLogRequestIsSentAgain() async throws {
        let log = AppLog(url: try tempLog(), client: "mac")
        let h = Harness(logTimeout: .milliseconds(100))
        h.client.appLog = log
        log.write("only line")
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let socket = try #require(h.sockets.first)
        try h.answerProbe(socket)
        await h.until { logFrames(socket).count >= 2 }
        let frames = logFrames(socket)
        #expect(frames.count >= 2)
        #expect(frames[0]["req"] as? Int != frames[1]["req"] as? Int)
        let msgs = frames.map { ($0["lines"] as? [[String: Any]])?.map { $0["msg"] as? String } }
        #expect(msgs[0] == ["only line"] && msgs[1] == ["only line"])
    }

    /// wheeld answers the first request after the client sent the batch again: that late `ok` still
    /// counts, so the batch is not left unacknowledged.
    @Test func aLateOkForATimedOutRequestAcknowledgesItsBatch() async throws {
        let log = AppLog(url: try tempLog(), client: "mac")
        let h = Harness(logTimeout: .milliseconds(100))
        h.client.appLog = log
        log.write("only line")
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let socket = try #require(h.sockets.first)
        try h.answerProbe(socket)
        await h.until { logFrames(socket).count >= 2 }
        let first = try #require(logFrames(socket).first?["req"] as? Int)
        #expect(log.pending() != nil)
        socket.deliver(#"{"ev":"ok","req":\#(first)}"#)
        await h.until { log.pending() == nil }
        #expect(log.pending() == nil)
    }

    /// A wheeld that never answers is sent the batch again after 1, 2, 4, 8 and 16 timeouts, and
    /// never waits longer than 16.
    @Test func anUnansweredLogRequestIsRetriedWithBackoff() async throws {
        let log = AppLog(url: try tempLog(), client: "mac")
        let waits = Waits()
        // Each wait is recorded and returns at once, so the order of waits is tested, not the scheduler.
        let h = Harness(logTimeout: .milliseconds(30), logWait: { waits.all.append($0); await Task.yield() })
        h.client.appLog = log
        log.write("only line")
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let socket = try #require(h.sockets.first)
        try h.answerProbe(socket)
        await h.until { waits.all.count >= 7 }
        #expect(Array(waits.all.prefix(7)) == [30, 60, 120, 240, 480, 480, 480].map { Duration.milliseconds($0) })
        #expect(logFrames(socket).count >= 7)
    }

    /// A batch wheeld refuses is skipped, so the lines written after it still go on the next connection.
    @Test func aRefusedBatchDoesNotBlockLaterLines() async throws {
        let log = AppLog(url: try tempLog(), client: "mac")
        let h = Harness()
        h.client.appLog = log
        log.write("refused line")
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let first = try #require(h.sockets.first)
        try h.answerProbe(first)
        await h.until { !logFrames(first).isEmpty }
        let req = try #require(logFrames(first).first?["req"] as? Int)
        first.deliver(#"{"ev":"error","req":\#(req),"code":"bad","message":"too big"}"#)
        await h.until { log.pending() == nil }
        #expect(log.pending() == nil)

        log.write("later line")
        first.fail("closed")
        await h.until { h.sockets.count == 2 && h.sockets[1].sent.count == 1 }
        try h.answerProbe(h.sockets[1])
        await h.until { !logFrames(h.sockets[1]).isEmpty }
        let sent = logFrames(h.sockets[1]).flatMap { $0["lines"] as? [[String: Any]] ?? [] }.map { $0["msg"] as? String }
        #expect(sent == ["later line"])
    }

    /// Two rolls before wheeld takes anything leave the saved file nowhere; the lines that vanished
    /// are reported as a line of their own ahead of the ones that remain.
    @Test func aDoubleRollIsReportedAsAGap() throws {
        let log = AppLog(url: try tempLog(), client: "mac", cap: 200)
        let long = String(repeating: "x", count: 60)
        for i in 1...10 { log.write("\(i) \(long)") }
        let batch = try #require(log.pending())
        let msgs = batch.lines.map(\.msg)
        // The notice carries an end offset, so wheeld drops it when the batch is sent again.
        #expect(batch.lines[0].end != nil)
        #expect(msgs[0].hasPrefix("app log gap:"))
        #expect(msgs.dropFirst().last == "10 \(long)")
        #expect(!msgs.dropFirst().contains { $0.hasPrefix("1 ") })
    }
}
