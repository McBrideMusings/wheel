import Foundation

/// A place in one terminal's output: `epoch` names the screen it was written on (a new one each
/// time wheeld starts the terminal), `offset` the bytes written before it.
public struct TermPosition: Codable, Sendable, Equatable {
    public var epoch: String
    public var offset: UInt64
    public init(epoch: String, offset: UInt64) {
        self.epoch = epoch
        self.offset = offset
    }
}

/// What a terminal's stream says besides its bytes, each a text frame (`TermStreamMsg` in
/// proto/src/lib.rs).
public enum TermStreamMsg: Decodable, Sendable, Equatable {
    /// The `replayBytes` binary bytes that follow come first. Unless `resumed`, they redraw the
    /// whole screen on a reset terminal; a resumed replay is the output since the asked position.
    /// `at` is where the output stands after the replay.
    case attached(replayBytes: Int, resumed: Bool, at: TermPosition, cols: Int, rows: Int)
    /// The shell ended; wheeld closes the stream after it.
    case exited(code: UInt32?)

    private enum CodingKeys: String, CodingKey { case type, replay_bytes, resumed, at, cols, rows, code }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .type) {
        case "attached":
            self = .attached(replayBytes: try c.decode(Int.self, forKey: .replay_bytes),
                             resumed: try c.decodeIfPresent(Bool.self, forKey: .resumed) ?? false,
                             at: try c.decode(TermPosition.self, forKey: .at),
                             cols: try c.decodeIfPresent(Int.self, forKey: .cols) ?? 0,
                             rows: try c.decodeIfPresent(Int.self, forKey: .rows) ?? 0)
        case "exited": self = .exited(code: try c.decodeIfPresent(UInt32.self, forKey: .code))
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .type, in: c, debugDescription: "no terminal stream message \(other)")
        }
    }
}

/// One terminal's own WebSocket to wheeld (`GET /term/<id>`): its output arrives as binary frames,
/// what is typed goes out as binary frames. A busy terminal fills only its own socket, never the
/// control connection or another terminal's. It does not dial again on its own: when it is lost
/// the owner opens a new one from `position`, and wheeld sends only what was missed.
@MainActor
public final class TermStream {
    public enum Event: Equatable, Sendable {
        case said(TermStreamMsg)
        case output(Data)
        /// The socket closed without the shell ending, or never opened.
        case lost(String)
    }

    /// Where the output read so far ends: the place a new stream resumes from.
    public private(set) var position: TermPosition?
    private let socket: any DaemonSocket
    private let onEvent: @MainActor (Event) -> Void
    private var open = true
    /// Bytes of the current replay still to come, and where the output stands once they are in.
    /// `position` moves there only when the whole replay has been read: a stream cut off inside
    /// it resumes from before it (a resumed replay) or asks for a fresh one (a fresh replay).
    private var replayLeft = 0
    private var afterReplay: TermPosition?

    /// The path and query of terminal `id`'s stream, resuming at `from` when given.
    public nonisolated static func target(id: String, from: TermPosition?) -> String {
        guard let from else { return "/term/\(id)" }
        return "/term/\(id)?from=\(from.epoch).\(from.offset)"
    }

    /// Stream on `socket` (opened at `target`, not yet resumed); each event goes to `onEvent`.
    public init(socket: any DaemonSocket, from: TermPosition?, onEvent: @escaping @MainActor (Event) -> Void) {
        self.socket = socket
        self.position = from
        self.onEvent = onEvent
        socket.maximumMessageSize = 1 << 20
        socket.resume()
        receive()
    }

    /// Type `data` into the terminal.
    public func send(_ data: Data) {
        guard open else { return }
        socket.send(.data(data)) { _ in }
    }

    /// Close the stream; no event follows.
    public func close() {
        guard open else { return }
        open = false
        socket.cancel(with: .normalClosure, reason: nil)
    }

    private func receive() {
        socket.receive { [weak self] result in
            Task { @MainActor in self?.got(result) }
        }
    }

    private func got(_ result: Result<URLSessionWebSocketTask.Message, Error>) {
        guard open else { return }
        switch result {
        case let .failure(error):
            open = false
            onEvent(.lost(error.localizedDescription))
            return
        case let .success(.data(data)):
            let replayed = min(replayLeft, data.count)
            replayLeft -= replayed
            if replayLeft == 0, let at = afterReplay {
                position = at
                afterReplay = nil
            }
            if replayLeft == 0 { position?.offset += UInt64(data.count - replayed) }
            onEvent(.output(data))
        case let .success(.string(text)):
            guard let said = try? JSONDecoder().decode(TermStreamMsg.self, from: Data(text.utf8)) else { break }
            if case let .attached(replayBytes, resumed, at, _, _) = said {
                if !resumed { position = nil }
                replayLeft = replayBytes
                if replayBytes == 0 { position = at } else { afterReplay = at }
            }
            onEvent(.said(said))
            if case .exited = said {
                close()
                return
            }
        @unknown default: break
        }
        receive()
    }
}
