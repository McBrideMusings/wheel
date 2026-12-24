import SwiftUI
import WebKit
import WheelUI

/// Hears a page start and stop making sound, from WebKit's own property for it (muted and paused media count as silent)
/// less the pages `PageSoundScript` calls quiet. A WebKit without the property hears nothing.
@MainActor
final class PageSound: NSObject {
    private nonisolated static let key = "_isPlayingAudio"
    private nonisolated let view: WKWebView
    private let changed: @MainActor (Bool) -> Void
    private var playing = false
    /// By frame: whether what it sends to the speakers is above silence.
    private var levels: [String: Bool] = [:]

    init?(_ view: WKWebView, changed: @escaping @MainActor (Bool) -> Void) {
        guard view.responds(to: NSSelectorFromString(Self.key)) else {
            Log.info("sound: this WebKit has no \(Self.key), so no pane is marked as sounding")
            return nil
        }
        self.view = view
        self.changed = changed
        super.init()
        view.addObserver(self, forKeyPath: Self.key, options: [.new], context: nil)
        let controller = view.configuration.userContentController
        controller.addUserScript(WKUserScript(source: PageSoundScript.script, injectionTime: .atDocumentStart, forMainFrameOnly: false))
        controller.add(Levels(self), name: PageSoundScript.handlerName)
    }

    override nonisolated func observeValue(forKeyPath keyPath: String?, of object: Any?, change: [NSKeyValueChangeKey: Any]?, context: UnsafeMutableRawPointer?) {
        let playing = (change?[.newKey] as? NSNumber)?.boolValue ?? false
        MainActor.assumeIsolated {
            self.playing = playing
            report()
        }
    }

    private func heard(_ body: Any) {
        guard let report = body as? [String: String], let frame = report["frame"], let state = report["state"] else { return }
        switch state {
        case "loud", "quiet": levels[frame] = state == "loud"
        case "new": levels = [:]
        default: levels[frame] = nil
        }
        self.report()
    }

    private func report() {
        let quiet = !levels.isEmpty && !levels.values.contains(true)
        changed(playing && !quiet)
    }

    /// The content controller keeps its handlers, so this one holds the listener weakly.
    private final class Levels: NSObject, WKScriptMessageHandler {
        private weak var sound: PageSound?
        init(_ sound: PageSound) { self.sound = sound }
        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            guard message.webView === sound?.view else { return }
            sound?.heard(message.body)
        }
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
