import AVFoundation
import WheelKit

/// Feeds AVFoundation a video file on wheeld's machine: each byte range it asks for is a
/// `GET /file`, so seeking fetches only what is shown.
final class VideoLoader: NSObject, AVAssetResourceLoaderDelegate, @unchecked Sendable {
    /// The most one request to wheeld asks for.
    private static let chunk: Int64 = 1 << 20

    private let files: Files
    private let path: String
    private let queue = DispatchQueue(label: "wheel.video-loader")

    init(files: Files, path: String) {
        self.files = files
        self.path = path
    }

    /// The player's item for the file. The item does not keep its loader: the caller does.
    func item() -> AVPlayerItem {
        // A custom scheme is what makes AVFoundation ask this delegate.
        let asset = AVURLAsset(url: URL(string: "wheel-file:///video")!)
        asset.resourceLoader.setDelegate(self, queue: queue)
        return AVPlayerItem(asset: asset)
    }

    func resourceLoader(_ resourceLoader: AVAssetResourceLoader,
                        shouldWaitForLoadingOfRequestedResource request: AVAssetResourceLoadingRequest) -> Bool {
        nonisolated(unsafe) let request = request
        Task { [files, path] in await Self.load(request, from: files, path: path) }
        return true
    }

    private static func load(_ request: AVAssetResourceLoadingRequest, from files: Files, path: String) async {
        let wanted = request.dataRequest
        var next = wanted?.requestedOffset ?? 0
        var end = wanted.map { $0.requestsAllDataToEndOfResource ? Int64.max : $0.requestedOffset + Int64($0.requestedLength) } ?? 1
        while next < end {
            if request.isCancelled { return }
            let last = min(next > Int64.max - chunk ? Int64.max : next + chunk, end) - 1
            guard let reply = try? await files.get(path: path, cwd: nil, range: next...last),
                  reply.status == 206, let total = reply.total, !reply.body.isEmpty else {
                await UILog.info("video \(path): the daemon sent no bytes at \(next)")
                request.finishLoading(with: URLError(.cannotLoadFromNetwork))
                return
            }
            if let info = request.contentInformationRequest {
                info.contentType = reply.header("content-type") == "video/quicktime" ? AVFileType.mov.rawValue : AVFileType.mp4.rawValue
                info.contentLength = total
                info.isByteRangeAccessSupported = true
            }
            end = min(end, total)
            next += Int64(reply.body.count)
            wanted?.respond(with: reply.body)
        }
        request.finishLoading()
    }
}
