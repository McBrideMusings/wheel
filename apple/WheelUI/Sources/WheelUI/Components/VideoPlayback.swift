import AVFoundation
import WheelKit
import SwiftUI

/// A `Video`'s player as the page drives it: `play` and `seek` apply the page's `playing` and `seek`, and `report` hears where
/// it is (`time`, `duration` in seconds, 0 until known, and `playing`) when the item is ready, about 4 times a second while it
/// plays, and when it starts, stops or jumps, each set of facts once.
@MainActor
final class VideoPlayback {
    let player: AVPlayer
    var report: (([String: JSONValue]) -> Void)?
    // Read once more in deinit, after the last use on the main actor.
    nonisolated(unsafe) private var timeToken: Any?
    private var observations: [NSKeyValueObservation] = []
    private var pendingSeek: Double?
    private var last: [String: JSONValue]?
    // Whether it plays, as last told to or reported by the player: a page's `playing` that matches it
    // is the page sending back what it heard, and starts nothing.
    private var playing: Bool?

    init(player: AVPlayer) {
        self.player = player
        timeToken = player.addPeriodicTimeObserver(forInterval: CMTime(seconds: 0.25, preferredTimescale: 600), queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.changed() }
        }
        observations = [player.observe(\.rate) { [weak self] _, _ in DispatchQueue.main.async { self?.changed() } }]
        if let item = player.currentItem {
            observations.append(item.observe(\.status) { [weak self] _, _ in DispatchQueue.main.async { self?.changed() } })
        }
    }

    deinit {
        if let timeToken { player.removeTimeObserver(timeToken) }
    }

    private var ready: Bool { player.currentItem?.status == .readyToPlay }

    func play(_ on: Bool?) {
        guard let on, on != playing else { return }
        playing = on
        switch on {
        case true:
            // Play at the end starts from the top, as the player's own button does.
            if let end = player.currentItem?.duration.seconds, end.isFinite, player.currentTime().seconds >= end { seek(0) }
            player.play()
        case false: player.pause()
        }
    }

    /// Seek to `seconds` now, or once the item is ready.
    func seek(_ seconds: Double?) {
        guard let seconds, seconds.isFinite else { return }
        pendingSeek = max(0, seconds)
        changed()
    }

    private func changed() {
        guard ready else { return }
        if let s = pendingSeek {
            pendingSeek = nil
            player.seek(to: CMTime(seconds: s, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: .zero)
        }
        let time = player.currentTime().seconds
        let duration = player.currentItem?.duration.seconds ?? .nan
        let facts: [String: JSONValue] = [
            "time": .number(time.isFinite ? (time * 1000).rounded() / 1000 : 0),
            "duration": .number(duration.isFinite ? duration : 0),
            "playing": .bool(player.rate != 0),
        ]
        guard facts != last else { return }
        last = facts
        playing = player.rate != 0
        report?(facts)
    }
}

/// The picture alone, with nothing drawn over it: a `Video` with `controls = false`.
#if os(macOS)
struct VideoPicture: NSViewRepresentable {
    let player: AVPlayer?
    func makeNSView(context: Context) -> PictureView { PictureView() }
    func updateNSView(_ view: PictureView, context: Context) { view.picture.player = player }
    final class PictureView: NSView {
        let picture = AVPlayerLayer()
        override init(frame: NSRect) {
            super.init(frame: frame)
            wantsLayer = true
            layer = picture
            picture.videoGravity = .resizeAspect
        }
        required init?(coder: NSCoder) { nil }
    }
}
#else
struct VideoPicture: UIViewRepresentable {
    let player: AVPlayer?
    func makeUIView(context: Context) -> PictureView { PictureView() }
    func updateUIView(_ view: PictureView, context: Context) { view.picture.player = player }
    final class PictureView: UIView {
        override class var layerClass: AnyClass { AVPlayerLayer.self }
        var picture: AVPlayerLayer { layer as! AVPlayerLayer }
        override init(frame: CGRect) {
            super.init(frame: frame)
            picture.videoGravity = .resizeAspect
        }
        required init?(coder: NSCoder) { nil }
    }
}
#endif
