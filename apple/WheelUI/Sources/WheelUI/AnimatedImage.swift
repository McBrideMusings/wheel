import ImageIO
import SwiftUI

/// How many frames encoded image data holds: more than one for an animated GIF, PNG or WebP.
func imageFrameCount(_ data: Data) -> Int {
    CGImageSourceCreateWithData(data as CFData, nil).map(CGImageSourceGetCount) ?? 0
}

/// An animated image played at its own frame delays by ImageIO's player
/// (`CGAnimateImageDataWithBlock`). SwiftUI's `Image` draws only the first frame.
/// It stops when the view is taken down, so a frame off a lazy list's screen costs nothing.
/// The phone only: the Mac client is GPUI's, which plays them itself.
struct AnimatedImage {
    /// What the data was read from; a new source starts a new player.
    let source: String
    let data: Data
}

/// One ImageIO player at a time for a view; a stopped one ends at its next frame.
@MainActor
final class AnimatedImagePlayer {
    private var playing: String?
    private var generation = 0

    func play(_ image: AnimatedImage, into show: @escaping @MainActor (CGImage) -> Void) {
        guard image.source != playing else { return }
        stop()
        playing = image.source
        let mine = generation
        CGAnimateImageDataWithBlock(image.data as CFData, nil) { [weak self] _, frame, stop in
            // ImageIO calls this on the main queue.
            MainActor.assumeIsolated {
                guard let self, self.generation == mine else { stop.pointee = true; return }
                show(frame)
            }
        }
    }

    func stop() {
        generation += 1
        playing = nil
    }
}

#if canImport(UIKit)
import UIKit

final class AnimatedImageView: UIImageView {
    let player = AnimatedImagePlayer()
}

extension AnimatedImage: UIViewRepresentable {
    func makeUIView(context: Context) -> AnimatedImageView {
        let view = AnimatedImageView()
        view.clipsToBounds = true
        for axis in [NSLayoutConstraint.Axis.horizontal, .vertical] {
            view.setContentHuggingPriority(.defaultLow, for: axis)
            view.setContentCompressionResistancePriority(.defaultLow, for: axis)
        }
        return view
    }

    func updateUIView(_ view: AnimatedImageView, context: Context) {
        // The frame is already the shape the page's `aspectRatio` gives it, as a resizable Image stretches to it.
        view.contentMode = .scaleToFill
        view.player.play(self) { [weak view] frame in view?.image = UIImage(cgImage: frame) }
    }

    static func dismantleUIView(_ view: AnimatedImageView, coordinator: ()) {
        view.player.stop()
    }
}
#endif
