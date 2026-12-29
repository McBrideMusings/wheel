#if os(iOS)
import AVKit
import SwiftUI
import UIKit

/// A reply's picture filling the screen: a pinch or a double tap zooms, a drag pans, and the close
/// button returns to the conversation where it was.
struct ChatLightbox: View {
    let image: ChatLinkResolver.FullImage
    var agent = ""
    let close: () -> Void
    var links: ChatLinkResolver?
    @State private var player: AVPlayer?
    /// The player's asset holds its loader weakly.
    @State private var loader: VideoLoader?

    var body: some View {
        ZStack(alignment: .topTrailing) {
            Color.black.ignoresSafeArea()
            if let source = image.video {
                VideoPlayer(player: player)
                    .padding(.top, 56)
                    .accessibilityIdentifier("chat-video-full")
                    .onAppear {
                        guard player == nil, let video = links?.video(source: source, agent: agent) else { return }
                        loader = video.loader
                        player = AVPlayer(playerItem: AVPlayerItem(asset: video.asset))
                        // Voice mode records under `.playAndRecord`, which plays too: changing it would end the microphone.
                        let session = AVAudioSession.sharedInstance()
                        if session.category != .playAndRecord { try? session.setCategory(.playback) }
                        player?.play()
                    }
                    .onDisappear {
                        player?.pause()
                        let session = AVAudioSession.sharedInstance()
                        if session.category == .playback { try? session.setActive(false, options: .notifyOthersOnDeactivation) }
                    }
            } else if let picture = UIImage(data: image.data) {
                ZoomingImage(image: picture).ignoresSafeArea()
            }
            Button(action: close) {
                Image(systemName: "xmark")
                    .font(.body.weight(.semibold))
                    .foregroundStyle(.white)
                    .frame(width: 44, height: 44)
                    .background(.black.opacity(0.65), in: Circle())
            }
            .accessibilityLabel("Close")
            .padding(12)
        }
    }
}

private struct ZoomingImage: UIViewRepresentable {
    let image: UIImage
    func makeUIView(context: Context) -> ZoomingScrollView { ZoomingScrollView(image: image) }
    func updateUIView(_ view: ZoomingScrollView, context: Context) {}
}

private final class ZoomingScrollView: UIScrollView, UIScrollViewDelegate {
    private let picture: UIImageView
    /// The size the picture was last fitted to, so a rotation fits it again.
    private var laid = CGSize.zero

    init(image: UIImage) {
        picture = UIImageView(image: image)
        super.init(frame: .zero)
        delegate = self
        maximumZoomScale = 8
        contentInsetAdjustmentBehavior = .never
        showsVerticalScrollIndicator = false
        showsHorizontalScrollIndicator = false
        picture.isAccessibilityElement = true
        picture.accessibilityIdentifier = "chat-image-full"
        addSubview(picture)
        let double = UITapGestureRecognizer(target: self, action: #selector(toggle))
        double.numberOfTapsRequired = 2
        addGestureRecognizer(double)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard let size = picture.image?.size, size.width > 0, size.height > 0, bounds.width > 0 else { return }
        if laid != bounds.size {
            laid = bounds.size
            zoomScale = 1
            let fit = min(bounds.width / size.width, bounds.height / size.height)
            picture.frame = CGRect(x: 0, y: 0, width: size.width * fit, height: size.height * fit)
            contentSize = picture.frame.size
        }
        centre()
    }

    private func centre() {
        picture.frame.origin = CGPoint(x: max(0, (bounds.width - picture.frame.width) / 2),
                                       y: max(0, (bounds.height - picture.frame.height) / 2))
    }

    func viewForZooming(in scrollView: UIScrollView) -> UIView? { picture }
    func scrollViewDidZoom(_ scrollView: UIScrollView) { centre() }

    @objc private func toggle(_ tap: UITapGestureRecognizer) {
        guard zoomScale <= 1 else { return setZoomScale(1, animated: true) }
        let point = tap.location(in: picture)
        let size = CGSize(width: bounds.width / 3, height: bounds.height / 3)
        zoom(to: CGRect(x: point.x - size.width / 2, y: point.y - size.height / 2, width: size.width, height: size.height), animated: true)
    }
}
#endif
