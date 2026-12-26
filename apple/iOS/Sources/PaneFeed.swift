import CryptoKit
import SwiftUI
import UIKit
import WebKit
import WheelKit
import WheelUI

/// The iPhone's side of a pane's live feed (ADR-0083): while wheeld says someone watches
/// `/feed/<pane>/phone`, pictures of this phone's own copy of the browser pane, each labelled with
/// where the finger is. The feed is watched only.
@MainActor
extension PhoneModel {
    func startFeed(_ id: UInt64, pane: String) {
        stopFeed(pane)
        guard let browser = browsers[pane] else { return endFeed(id, "the iPhone sends browser panes only") }
        guard browser.onScreen else { return endFeed(id, RenderRefusal.notShown) }
        fed[pane] = id
        feedTasks[pane] = Task { [weak self] in await self?.sendFeed(id, pane: pane) }
        Log.info("pane feed \(id) of \(pane) started")
    }

    /// Stop sending `pane`'s pictures; wheeld is told nothing.
    func stopFeed(_ pane: String) {
        feedTasks.removeValue(forKey: pane)?.cancel()
        if let id = fed.removeValue(forKey: pane) { Log.info("pane feed \(id) of \(pane) stopped") }
    }

    func stopFeed(id: UInt64) {
        if let pane = fed.first(where: { $0.value == id })?.key { stopFeed(pane) }
    }

    func stopFeeds() {
        for pane in Array(fed.keys) { stopFeed(pane) }
    }

    /// The person stopped it, or it cannot go on: the watcher hears why.
    func endFeed(_ pane: String, why: String) {
        guard let id = fed[pane] else { return }
        stopFeed(pane)
        endFeed(id, why)
    }

    private func endFeed(_ id: UInt64, _ why: String) {
        Log.info("pane feed \(id) ended: \(why)")
        client?.send(.feedEnded(id: id, message: why))
    }

    private func sendFeed(_ id: UInt64, pane: String) async {
        var sent: SHA256.Digest?
        while !Task.isCancelled, fed[pane] == id, let browser = browsers[pane] {
            let began = ContinuousClock.now
            // Off screen or in the background: the watcher keeps the last picture.
            if browser.onScreen, let frame = await browser.feedFrame() {
                guard !Task.isCancelled, let renders = renders() else { return }
                let query = frame.query()
                let digest = await Task.detached { SHA256.hash(data: frame.jpeg + Data(frame.label.utf8)) }.value
                if digest != sent {
                    do {
                        guard try await renders.picture(id: id, query: query, jpeg: frame.jpeg) else {
                            return stopFeed(id: id)
                        }
                        sent = digest
                    } catch {
                        if !Task.isCancelled { endFeed(pane, why: "a picture did not reach wheeld: \(error.localizedDescription)") }
                        return
                    }
                }
            }
            // Rest at least twice as long as the picture took, so a slow phone is not kept busy drawing.
            try? await Task.sleep(for: max(.milliseconds(100), (ContinuousClock.now - began) * 2))
        }
    }
}

/// One picture of a browser pane and what the finger was doing.
struct FeedFrame: Sendable {
    var jpeg: Data
    /// In the picture's pixels.
    var finger: CGPoint?

    var label: String { finger.map { "\(Int($0.x)),\(Int($0.y))" } ?? "" }

    func query() -> String {
        let time = Int(Date().timeIntervalSince1970 * 1000)
        return finger == nil ? "time=\(time)" : "time=\(time)&pointer=\(label)&buttons=left"
    }
}

extension PhoneBrowser {
    /// Whether the page is in front of the person now.
    var onScreen: Bool {
        guard UIApplication.shared.applicationState == .active, let window = view.window, !view.isHidden else { return false }
        // Nothing over it: the panes list, a sheet or a menu would hide the red frame and Stop Watching.
        let middle = view.convert(CGPoint(x: view.bounds.midX, y: view.bounds.midY), to: window)
        return window.hitTest(middle, with: nil)?.isDescendant(of: view) == true
    }

    /// The page as it is now, at two pixels a point, with the finger's place in it.
    func feedFrame() async -> FeedFrame? {
        let width = view.bounds.width
        guard width > 0 else { return nil }
        let configuration = WKSnapshotConfiguration()
        configuration.snapshotWidth = NSNumber(value: Double(width * 2 / max(view.traitCollection.displayScale, 1)))
        let finger = touches.take()
        let image: UIImage? = await withCheckedContinuation { continuation in
            view.takeSnapshot(with: configuration) { image, _ in continuation.resume(returning: image) }
        }
        guard let image else { return nil }
        let scale = image.size.width * image.scale / width
        let jpeg = await Task.detached { image.jpegData(compressionQuality: 0.9) }.value
        return jpeg.map { FeedFrame(jpeg: $0, finger: finger.map { CGPoint(x: $0.x * scale, y: $0.y * scale) }) }
    }
}

/// Watches where a finger is on a page without ever taking a touch from it.
final class TouchWatch: UIGestureRecognizer, UIGestureRecognizerDelegate {
    private var tracked: UITouch?
    private var down: CGPoint?
    /// A tap that began and ended between two pictures.
    private var tapped: CGPoint?

    override init(target: Any?, action: Selector?) {
        super.init(target: target, action: action)
        cancelsTouchesInView = false
        delaysTouchesBegan = false
        delaysTouchesEnded = false
        delegate = self
    }

    /// Where the finger is now, or where one was since the last picture.
    func take() -> CGPoint? {
        defer { tapped = nil }
        return down ?? tapped
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        guard tracked == nil, let touch = touches.first else { return }
        tracked = touch
        down = touch.location(in: view)
        tapped = down
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
        if let tracked, touches.contains(tracked) { down = tracked.location(in: view) }
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) { lift(touches, event) }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) { lift(touches, event) }

    private func lift(_ touches: Set<UITouch>, _ event: UIEvent) {
        if let tracked, touches.contains(tracked) {
            self.tracked = nil
            down = nil
        }
        // The last finger up ends this round; UIKit then resets the recognizer for the next.
        if event.touches(for: self)?.allSatisfy({ $0.phase == .ended || $0.phase == .cancelled }) != false { state = .failed }
    }

    override func reset() {
        tracked = nil
        down = nil
    }

    override func canPrevent(_ other: UIGestureRecognizer) -> Bool { false }
    override func canBePrevented(by other: UIGestureRecognizer) -> Bool { false }

    func gestureRecognizer(_ recognizer: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool { true }
}

/// Over a watched browser pane: the red frame and the button that stops the watching.
struct WatchedFrame: View {
    /// How much of the foot the home indicator covers.
    let foot: CGFloat
    let stop: () -> Void

    var body: some View {
        ZStack(alignment: .bottom) {
            // Follows the screen's rounded corners; half of the line falls outside, leaving 2 points.
            ConcentricRectangle()
                .stroke(Racks.Tone.stopped.color, lineWidth: 4)
                .ignoresSafeArea(.container)
                .allowsHitTesting(false)
            Button(action: stop) {
                Text("Stop Watching")
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(Racks.Tone.textPrimary.color)
                    .padding(.horizontal, 16)
                    .frame(height: 32)
                    .floating(Capsule())
            }
            .buttonStyle(.plain)
            .environment(\.colorScheme, .dark)
            .accessibilityIdentifier("stop-watching")
            .padding(.bottom, foot + 8)
        }
    }
}
