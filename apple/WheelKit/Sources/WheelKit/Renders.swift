import Foundation

/// Answers the daemon's `renderPane`, and `inspectPane`'s `shot` and `record`, with the picture's or
/// movie's bytes: `PUT /render/<id>`, over the same pinned connection and bearer token as `Files`.
/// A refusal goes on the socket as `renderRefused`.
public struct Renders: Sendable {
    private let client: PinnedHTTP
    private let daemon: URL
    private let token: String

    /// `daemon` is the pairing's WebSocket address (`wss://host:port/ws`); answers go to the same
    /// host and port over HTTPS.
    public init(client: PinnedHTTP, daemon: URL, token: String) {
        self.client = client
        self.daemon = daemon
        self.token = token
    }

    /// Where the answer to `id` goes: a movie's frames and milliseconds ride in the query
    /// (`render_target` in `proto/src/lib.rs`).
    static func address(daemon: URL, id: UInt64, film: (frames: UInt64, millis: UInt64)?) -> URL {
        var parts = URLComponents(url: daemon, resolvingAgainstBaseURL: false) ?? URLComponents()
        parts.scheme = parts.scheme == "ws" ? "http" : "https"
        parts.path = "/render/\(id)"
        parts.percentEncodedQuery = film.map { "frames=\($0.frames)&millis=\($0.millis)" }
        return parts.url ?? daemon
    }

    /// Send `data` as the answer to `id`; throws the daemon's reason when it does not take it.
    public func answer(id: UInt64, data: Data, film: (frames: UInt64, millis: UInt64)? = nil) async throws {
        var request = URLRequest(url: Self.address(daemon: daemon, id: id, film: film))
        request.httpMethod = "PUT"
        request.httpBody = data
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        request.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
        let (head, body) = try await client.open(request)
        var reply = Data()
        for try await chunk in body { reply.append(chunk) }
        guard head.status == 204 else {
            let said = String(decoding: reply, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            throw UploadFailed(said.isEmpty ? "the daemon answered \(head.status)" : said)
        }
    }
}
