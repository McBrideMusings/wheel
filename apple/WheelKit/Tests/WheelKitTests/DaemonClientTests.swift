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

/// Stands in for the client's ping and pong waits: each lasts until the test releases it.
@MainActor
private final class Waits {
    private var held: [CheckedContinuation<Void, Never>] = []
    var holding: Bool { !held.isEmpty }
    func wait() async { await withCheckedContinuation { held.append($0) } }
    func release() { if holding { held.removeFirst().resume() } }
}

@MainActor
private final class Harness {
    var sockets: [FakeSocket] = []
    var connects: [ServerMsg] = []
    var messages: [ServerMsg] = []
    var states: [DaemonClient.Connection] = []
    let client: DaemonClient

    init(token: @escaping @Sendable () async throws -> String = { "tok" }, pairingAs: String? = nil, pingInterval: Duration = .seconds(5), pongTimeout: Duration = .seconds(10), pingWait: @escaping @MainActor (Duration) async -> Void = { try? await Task.sleep(for: $0) }, now: @escaping @MainActor () -> ContinuousClock.Instant = { .now }) {
        var made: ((FakeSocket) -> Void)?
        client = DaemonClient(
            endpoint: DaemonEndpoint(url: URL(string: "ws://127.0.0.1:7499/ws")!, token: token, pairingAs: pairingAs),
            retryDelay: .milliseconds(20),
            pingInterval: pingInterval,
            pongTimeout: pongTimeout,
            pingWait: pingWait,
            now: now,
            makeSocket: { url in
                let socket = FakeSocket(url: url)
                made?(socket)
                return socket
            }
        )
        // Weak: a connect already under way keeps the client alive after the test releases the harness.
        made = { [weak self] in self?.sockets.append($0) }
        client.onConnect = { [weak self] in self?.connects.append($0) }
        client.onMessage = { [weak self] in self?.messages.append($0) }
        client.onConnection = { [weak self] in self?.states.append($0) }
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
    static let ops = #"["status","term_detach","pane_info"]"#

    static func status(req: Int?, uptime: Int, compat: UInt32 = ServerOffer.clientCompat) -> String {
        let r = req.map { "\"req\":\($0)," } ?? ""
        return "{\(r)\"ev\":\"status\",\"version\":\"0\",\"log_path\":\"/l\",\"uptime_secs\":\(uptime),\"compat\":\(compat),\"ops\":\(ops),\"quiet_ops\":[\"pane_info\"],\"terms\":[],\"perms\":[],\"spaces\":[],\"agents\":[]}"
    }
}

@MainActor
struct DaemonClientTests {
    @Test func aNewCredentialIsPresentedOnASecondSocket() async throws {
        let h = Harness()
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        try h.answerProbe(try #require(h.sockets.first))
        await h.until { h.client.connection == .connected }
        h.client.endpoint = DaemonEndpoint(url: URL(string: "ws://127.0.0.1:7499/ws")!, token: DaemonEndpoint.token("own"))
        await h.client.presentCredential()
        let presented = try #require(h.sockets.last)
        #expect(presented.url.absoluteString == "ws://127.0.0.1:7499/ws?token=own")
        #expect(presented.resumed && !presented.cancelled)
        presented.deliver(Harness.status(req: 1, uptime: 1))
        #expect(presented.cancelled)
        #expect(h.sockets.first?.cancelled == false)
    }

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
        await h.until { !h.states.isEmpty }
        // The recorded change, not the current state: the retry is back at .connecting 20 ms later.
        guard case let .unreachable(reason)? = h.states.first else { Issue.record("states \(h.states)"); return }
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

    /// A request of an op wheeld calls traffic is logged to the quiet sink when it worked and to
    /// the shipped one when it failed; any other op's goes to the shipped one either way.
    @Test func aQuietOpIsShippedOnlyWhenItFails() async throws {
        let (h, socket) = try await pinged { _ in }
        var shipped: [String] = [], quiet: [String] = []
        h.client.log = { shipped.append($0) }
        h.client.quietLog = { quiet.append($0) }
        h.client.send(.paneInfo(req: 1, pane: "p1"))
        h.client.send(.paneInfo(req: 2, pane: "p1"))
        socket.deliver(#"{"ev":"ok","req":1}"#)
        await h.until { !quiet.isEmpty }
        socket.deliver(#"{"ev":"error","req":2,"message":"no such pane"}"#)
        await h.until { shipped.contains { $0.hasPrefix("request op=pane_info") } }
        #expect(quiet.count == 1 && quiet[0].contains("ok=true"))
        #expect(shipped.filter { $0.hasPrefix("request ") }.count == 1)
        #expect(shipped.first { $0.hasPrefix("request ") }?.contains("ok=false") == true)
    }

    /// A connected client whose pings go out every 10 ms and may go unanswered for 30 ms.
    private func pinged(pingWait: @escaping @MainActor (Duration) async -> Void = { try? await Task.sleep(for: $0) }, now: @escaping @MainActor () -> ContinuousClock.Instant = { .now }, _ set: (FakeSocket) -> Void) async throws -> (Harness, FakeSocket) {
        let h = Harness(pingInterval: .milliseconds(10), pongTimeout: .milliseconds(30), pingWait: pingWait, now: now)
        h.client.start()
        await h.until { h.sockets.first?.sent.count == 1 }
        let socket = try #require(h.sockets.first)
        set(socket)
        try h.answerProbe(socket)
        await h.until { h.client.connection == .connected }
        return (h, socket)
    }

    @Test func anUnansweredPingDropsTheConnectionAndAnswersWhatWasWaiting() async throws {
        // The waits are the test's and the clock stands still, so the ping can only go unanswered after the send.
        let waits = Waits()
        let at = ContinuousClock.now
        let (h, socket) = try await pinged(pingWait: { _ in await waits.wait() }, now: { at }) { $0.pongs = false }
        h.client.send(.paneInfo(req: 77, pane: "p1"))
        await h.until { waits.holding }
        waits.release() // the ping goes out
        await h.until { socket.pings == 1 && waits.holding }
        waits.release() // and goes unanswered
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
