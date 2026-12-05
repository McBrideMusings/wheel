import Foundation

/// How an embedded artifact's page says how tall its document is, so a `WebView{height = "content"}` grows to fit it
/// (ADR-0047). The Mac's GPUI client reads this same script out of this file.
public enum EmbedSize {
    /// The message handler the script posts to.
    public static let handlerName = "wheelSize"

    /// Posts the height of the document's root box, in CSS pixels rounded up, at load and whenever it changes. The root
    /// box, not `scrollHeight`, which never reports less than the view's own height, so a page could only grow.
    public static let script = #"""
    (() => {
      const handler = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.wheelSize;
      if (!handler) return;
      let last = -1;
      const post = () => {
        const h = Math.ceil(document.documentElement.getBoundingClientRect().height);
        if (h !== last) { last = h; handler.postMessage(h); }
      };
      new ResizeObserver(post).observe(document.documentElement);
      addEventListener('load', post);
      post();
    })();
    """#

    /// The height a fitted embed takes before its page has said how tall it is.
    public static let unmeasured: Double = 160
}
