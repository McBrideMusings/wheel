import AVFoundation
import UniformTypeIdentifiers
import WheelKit

/// Feeds AVFoundation a video or audio file on wheeld's machine: each byte range it asks for is a
/// `GET /file`, so seeking fetches only what is shown.
public final class VideoLoader: NSObject, AVAssetResourceLoaderDelegate, @unchecked Sendable {
    /// The most one request to wheeld asks for.
    private static let chunk: Int64 = 1 << 20

    private let path: String
    private let fetch: @Sendable (ClosedRange<Int64>) async throws -> Files.Reply
    private let queue = DispatchQueue(label: "wheel.video-loader")

    /// A file on wheeld's machine, a relative `path` read against `cwd`.
    init(files: Files, path: String, cwd: String? = nil) {
        self.path = path
        fetch = { try await files.get(path: path, cwd: cwd, range: $0) }
    }

    /// A file a Files pane shows, named relative to the pane's folder.
    public init(files: Files, pane: String, path: String) {
        self.path = path
        fetch = { try await files.get(pane: pane, path: path, range: $0) }
    }

    /// The player's item for the file. The item does not keep its loader: the caller does.
    public func item() -> AVPlayerItem {
        // A custom scheme is what makes AVFoundation ask this delegate.
        let asset = AVURLAsset(url: URL(string: "wheel-file:///video")!)
        asset.resourceLoader.setDelegate(self, queue: queue)
        return AVPlayerItem(asset: asset)
    }

    public func resourceLoader(_ resourceLoader: AVAssetResourceLoader,
                        shouldWaitForLoadingOfRequestedResource request: AVAssetResourceLoadingRequest) -> Bool {
        nonisolated(unsafe) let request = request
        Task { [fetch, path] in await Self.load(request, fetch: fetch, path: path) }
        return true
    }

    private static func load(_ request: AVAssetResourceLoadingRequest,
                             fetch: @Sendable (ClosedRange<Int64>) async throws -> Files.Reply, path: String) async {
        let wanted = request.dataRequest
        var next = wanted?.requestedOffset ?? 0
        var end = wanted.map { $0.requestsAllDataToEndOfResource ? Int64.max : $0.requestedOffset + Int64($0.requestedLength) } ?? 1
        while next < end {
            if request.isCancelled { return }
            let last = min(next > Int64.max - chunk ? Int64.max : next + chunk, end) - 1
            guard let reply = try? await fetch(next...last),
                  reply.status == 206, let total = reply.total, !reply.body.isEmpty else {
                await UILog.info("media \(path): the daemon sent no bytes at \(next)")
                request.finishLoading(with: URLError(.cannotLoadFromNetwork))
                return
            }
            if let info = request.contentInformationRequest {
                info.contentType = Self.type(mime: reply.header("content-type"), path: path)
                info.contentLength = total
                info.isByteRangeAccessSupported = true
            }
            end = min(end, total)
            next += Int64(reply.body.count)
            wanted?.respond(with: reply.body)
        }
        request.finishLoading()
    }

    /// The type AVFoundation is told the bytes are: wheeld's content type, else the file's extension, else MPEG-4.
    static func type(mime: String?, path: String) -> String {
        let named = [mime.flatMap { UTType(mimeType: $0.split(separator: ";").first.map(String.init) ?? $0) },
                     UTType(filenameExtension: (path as NSString).pathExtension)]
            .compactMap { $0 }.first { $0.conforms(to: .audiovisualContent) }
        return named?.identifier ?? AVFileType.mp4.rawValue
    }
}
