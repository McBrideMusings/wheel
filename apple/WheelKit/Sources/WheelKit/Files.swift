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
        address(daemon: daemon, query: "path=\(queryValue(path))" + (cwd.map { "&cwd=\(queryValue($0))" } ?? ""))
    }

    /// The address of `path`, relative to Files pane `pane`'s folder (ADR-0068).
    static func address(daemon: URL, pane: String, path: String) -> URL {
        address(daemon: daemon, query: "pane=\(queryValue(pane))&path=\(queryValue(path))")
    }

    private static func queryValue(_ text: String) -> String {
        var plain = CharacterSet(charactersIn: "-._~")
        plain.insert(charactersIn: "A"..."Z")
        plain.insert(charactersIn: "a"..."z")
        plain.insert(charactersIn: "0"..."9")
        return text.addingPercentEncoding(withAllowedCharacters: plain) ?? ""
    }

    private static func address(daemon: URL, query: String) -> URL {
        var parts = URLComponents(url: daemon, resolvingAgainstBaseURL: false) ?? URLComponents()
        parts.scheme = parts.scheme == "ws" ? "http" : "https"
        parts.path = "/file"
        parts.percentEncodedQuery = query
        return parts.url ?? daemon
    }

    public func get(path: String, cwd: String?, range: ClosedRange<Int64>? = nil) async throws -> Reply {
        try await get(Self.address(daemon: daemon, path: path, cwd: cwd), range: range)
    }

    /// The bytes wheeld serves at `target`, a path of its own such as an MCP server's logo.
    public func get(target: String) async throws -> Reply {
        var parts = URLComponents(url: daemon, resolvingAgainstBaseURL: false) ?? URLComponents()
        parts.scheme = parts.scheme == "ws" || parts.scheme == "http" ? "http" : "https"
        parts.path = target
        parts.query = nil
        return try await get(parts.url ?? daemon, range: nil)
    }

    /// `path` under Files pane `pane`'s folder; the reply's `etag` is the version read. With `unless`, a file still
    /// at that `etag` is answered 304 with no body.
    public func get(pane: String, path: String, range: ClosedRange<Int64>? = nil, unless: String? = nil) async throws -> Reply {
        try await get(Self.address(daemon: daemon, pane: pane, path: path), range: range, unless: unless)
    }

    /// Copy `path` under Files pane `pane`'s folder to `to` as its bytes arrive, so a large file never sits in memory.
    /// Returns the status; a file is written only for a 200.
    public func download(pane: String, path: String, to: URL) async throws -> Int {
        var request = URLRequest(url: Self.address(daemon: daemon, pane: pane, path: path))
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        let (head, body) = try await client.open(request)
        guard head.status == 200 else { return head.status }
        FileManager.default.createFile(atPath: to.path, contents: nil)
        let file = try FileHandle(forWritingTo: to)
        defer { try? file.close() }
        for try await chunk in body { try file.write(contentsOf: chunk) }
        return head.status
    }

    /// Write `body` to `path` under Files pane `pane`'s folder, guarded by `ifMatch`, the `etag`
    /// read. A 412 says the file moved on since; a 200's `etag` is the version written.
    public func put(pane: String, path: String, ifMatch: String?, body: Data) async throws -> Reply {
        var request = URLRequest(url: Self.address(daemon: daemon, pane: pane, path: path))
        request.httpMethod = "PUT"
        request.httpBody = body
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        if let ifMatch { request.setValue(ifMatch, forHTTPHeaderField: "If-Match") }
        return try await read(request)
    }

    private func get(_ url: URL, range: ClosedRange<Int64>?, unless: String? = nil) async throws -> Reply {
        var request = URLRequest(url: url)
        if let unless { request.setValue(unless, forHTTPHeaderField: "If-None-Match") }
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        if let range { request.setValue("bytes=\(range.lowerBound)-\(range.upperBound)", forHTTPHeaderField: "Range") }
        return try await read(request)
    }

    private func read(_ request: URLRequest) async throws -> Reply {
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
