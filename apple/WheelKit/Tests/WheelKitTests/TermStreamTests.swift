import Foundation
import Testing
@testable import WheelKit

/// A terminal stream's socket, its frames played by the test.
private final class StreamSocket: DaemonSocket, @unchecked Sendable {
    var maximumMessageSize = 0
    private var waiting: (@Sendable (Result<URLSessionWebSocketTask.Message, Error>) -> Void)?
    func resume() {}
    func send(_ message: URLSessionWebSocketTask.Message, completionHandler: @escaping @Sendable (Error?) -> Void) { completionHandler(nil) }
    func receive(completionHandler: @escaping @Sendable (Result<URLSessionWebSocketTask.Message, Error>) -> Void) { waiting = completionHandler }
    func cancel(with closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?) {}
    func ping(_ pong: @escaping @Sendable () -> Void) {}
    func traffic(_ done: @escaping @Sendable (Int, Int) -> Void) { done(0, 0) }
    var ready: Bool { waiting != nil }
    func deliver(_ message: URLSessionWebSocketTask.Message) {
        let handler = waiting
        waiting = nil
        handler?(.success(message))
    }
}

@MainActor
struct TermStreamTests {
    /// Plays `message` and waits until the stream has taken it and asked for the next frame.
    private func play(_ socket: StreamSocket, _ message: URLSessionWebSocketTask.Message) async {
        socket.deliver(message)
        for _ in 0..<1000 where !socket.ready { await Task.yield() }
        #expect(socket.ready)
    }

    private func attached(_ bytes: Int, resumed: Bool, offset: UInt64) -> URLSessionWebSocketTask.Message {
        .string(#"{"type":"attached","replay_bytes":\#(bytes),"resumed":\#(resumed),"at":{"epoch":"e","offset":\#(offset)},"cols":80,"rows":24}"#)
    }

    @Test func thePositionMovesPastAReplayOnlyOnceAllOfItIsIn() async {
        let socket = StreamSocket()
        let start = TermPosition(epoch: "e", offset: 100)
        let stream = TermStream(socket: socket, from: start) { _ in }
        // A resumed replay cut off part way resumes from where it began.
        await play(socket, attached(10, resumed: true, offset: 110))
        await play(socket, .data(Data("part".utf8)))
        #expect(stream.position == start)
        await play(socket, .data(Data("of-it!".utf8)))
        #expect(stream.position == TermPosition(epoch: "e", offset: 110))
        await play(socket, .data(Data("live".utf8)))
        #expect(stream.position?.offset == 114)
        // A fresh replay cut off part way has no position: the next stream asks for a fresh one.
        await play(socket, attached(6, resumed: false, offset: 500))
        await play(socket, .data(Data("scr".utf8)))
        #expect(stream.position == nil)
        await play(socket, .data(Data("een".utf8)))
        #expect(stream.position == TermPosition(epoch: "e", offset: 500))
    }
}
