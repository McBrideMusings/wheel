import Foundation

/// Reads pictures and videos off the paired Mac: `GET /file?path=…&cwd=…`, over the same pinned
/// connection and bearer token as `Uploads`.
public struct Files: Sendable {
    /// One answer: the bytes asked for, or the daemon's reason for sending none.
    public struct Reply: Sendable {
        public let status: Int
        public let headers: [String: String]
        public let body: Data

        public func header(_ name: String) -> String? {
            headers.first { $0.key.lowercased() == name }?.value
        }

        /// The whole file's length, from a ranged answer's `Content-Range`.
        public var total: Int64? {
            header("content-range").flatMap { $0.split(separator: "/").last }.flatMap { Int64($0) }
        }
    }

    private let client: PinnedHTTP
    private let daemon: URL
    private let token: String

    /// `daemon` is the pairing's WebSocket address (`wss://host:port/ws`); files come from the same
    /// host and port over HTTPS.
    public init(client: PinnedHTTP, daemon: URL, token: String) {
        self.client = client
        self.daemon = daemon
        self.token = token
    }

    /// The address of the file `path` on the daemon's machine, a relative one read against `cwd`.
    static func address(daemon: URL, path: String, cwd: String?) -> URL {
        var plain = CharacterSet(charactersIn: "-._~")
        plain.insert(charactersIn: "A"..."Z")
        plain.insert(charactersIn: "a"..."z")
        plain.insert(charactersIn: "0"..."9")
        let value = { (text: String) in text.addingPercentEncoding(withAllowedCharacters: plain) ?? "" }
        var parts = URLComponents(url: daemon, resolvingAgainstBaseURL: false) ?? URLComponents()
        parts.scheme = parts.scheme == "ws" ? "http" : "https"
        parts.path = "/file"
        parts.percentEncodedQuery = "path=\(value(path))" + (cwd.map { "&cwd=\(value($0))" } ?? "")
        return parts.url ?? daemon
    }

    public func get(path: String, cwd: String?, range: ClosedRange<Int64>? = nil) async throws -> Reply {
        var request = URLRequest(url: Self.address(daemon: daemon, path: path, cwd: cwd))
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        if let range { request.setValue("bytes=\(range.lowerBound)-\(range.upperBound)", forHTTPHeaderField: "Range") }
        let (head, body) = try await client.open(request)
        var data = Data()
        for try await chunk in body { data.append(chunk) }
        return Reply(status: head.status, headers: head.headers, body: data)
    }

    /// The picture at `path`, or why there is none.
    public func image(path: String, cwd: String?) async -> FileImage {
        do {
            let reply = try await get(path: path, cwd: cwd)
            let resolved = reply.header("wheel-path")?.removingPercentEncoding ?? path
            guard reply.status == 200 else {
                let said = String(decoding: reply.body, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
                return FileImage(path: resolved, found: false, error: said.isEmpty ? "the daemon answered \(reply.status)" : said)
            }
            return FileImage(path: resolved, found: true, mime: reply.header("content-type"), data: reply.body)
        } catch {
            return FileImage(path: path, found: false, error: error.localizedDescription)
        }
    }
}
