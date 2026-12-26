import Foundation
import WebKit

/// The frames of a browser pane's page, so `eval_frame` (`wheel pane eval --frame`) can run a script
/// inside one, a game in an iframe from another origin included. The Mac's GPUI client reads the
/// script out of this file.
@MainActor
public final class PageFrames {
    /// The message handler the script posts to.
    public nonisolated static let handlerName = "wheelFrame"

    /// Runs in every frame at document start. The main frame's `new` drops the last page's frames;
    /// `shown` puts back a frame of a page restored by Back, which runs no document-start script.
    public nonisolated static let script = #"""
    (() => {
      const handler = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.wheelFrame;
      if (!handler) return;
      handler.postMessage('new');
      window.addEventListener('pageshow', (event) => { if (event.persisted) handler.postMessage('shown'); });
    })();
    """#

    /// Oldest first, one per address.
    private var frames: [WKFrameInfo] = []

    public init() {}

    /// Takes one message of the script's. A popup shares its opener's handlers, so only `web`'s count.
    public func heard(_ message: WKScriptMessage, from web: WKWebView) {
        guard message.webView === web else { return }
        let frame = message.frameInfo
        if frame.isMainFrame {
            if message.body as? String == "new" { frames = [] }
            return
        }
        frames.removeAll { $0.request.url == frame.request.url }
        frames.append(frame)
    }

    /// `eval_frame`'s `arg`, `{"frame": <address start>, "script": …}`, run in the newest frame whose
    /// address, as `address` names it, starts with that.
    public func eval(_ web: WKWebView, arg: String, address: (URL) -> String) async -> BrowserInspect.Outcome {
        guard let fields = (try? JSONSerialization.jsonObject(with: Data(arg.utf8))) as? [String: String],
              let wanted = fields["frame"], let script = fields["script"]
        else { return .refused("eval_frame needs a frame address and a script") }
        let named = frames.compactMap { frame in frame.request.url.map { (address($0), frame) } }
        guard let found = named.last(where: { $0.0.hasPrefix(wanted) }) else {
            let seen = named.map(\.0).joined(separator: ", ")
            return .refused("no frame's address starts with \(wanted); the page's frames: \(seen.isEmpty ? "none" : seen)")
        }
        // A frame that moved on keeps its handle, so ask the document where it is now.
        guard case let .success(href) = await BrowserInspect.eval(web, "location.href", in: found.1),
              let now = (try? JSONDecoder().decode(String.self, from: Data(href.utf8))).flatMap(URL.init(string:)).map(address),
              now.hasPrefix(wanted)
        else { return .refused("the frame at \(found.0) has moved to another address") }
        switch await BrowserInspect.eval(web, script, in: found.1) {
        case let .success(text): return .text(text)
        case let .failure(refusal): return .refused(refusal.message)
        }
    }
}
