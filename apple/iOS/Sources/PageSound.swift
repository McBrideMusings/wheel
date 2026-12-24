import SwiftUI
import WebKit
import WheelUI

/// Hears a page start and stop making sound, from WebKit's own property for it: muted and paused media count as silent.
/// A WebKit without the property hears nothing.
@MainActor
final class PageSound: NSObject {
    private nonisolated static let key = "_isPlayingAudio"
    private nonisolated let view: WKWebView
    private let changed: @MainActor (Bool) -> Void

    init?(_ view: WKWebView, changed: @escaping @MainActor (Bool) -> Void) {
        guard view.responds(to: NSSelectorFromString(Self.key)) else {
            Log.info("sound: this WebKit has no \(Self.key), so no pane is marked as sounding")
            return nil
        }
        self.view = view
        self.changed = changed
        super.init()
        view.addObserver(self, forKeyPath: Self.key, options: [.new], context: nil)
    }

    override nonisolated func observeValue(forKeyPath keyPath: String?, of object: Any?, change: [NSKeyValueChangeKey: Any]?, context: UnsafeMutableRawPointer?) {
        let playing = (change?[.newKey] as? NSNumber)?.boolValue ?? false
        MainActor.assumeIsolated { changed(playing) }
    }

    deinit { view.removeObserver(self, forKeyPath: Self.key) }
}

/// The speaker between an icon and a name: a pane there makes sound and is not on screen.
struct SoundMark: View {
    var body: some View {
        Image(systemName: "speaker.wave.2").font(.system(size: 14, weight: .medium))
            .foregroundStyle(Racks.Tone.textPrimary.color)
            .accessibilityLabel("Playing sound")
    }
}
