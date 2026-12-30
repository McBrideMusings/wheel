import WebKit

/// Whether what a page shows arrived whole. A page asks wheeld for its document, then for its scripts, styles and data;
/// WebKit finishes the load even when one of those was lost with the connection.
@MainActor
public final class PageLoad {
    private var number = 0
    private var ended = false
    private var lost = false
    /// The HTTP status of the document shown.
    public var status: Int?

    public init() {}

    /// Another load of the page began.
    public func started() {
        number += 1
        ended = false
        lost = false
    }

    public func finished() { ended = true }

    /// The load failed with `error`. One stopped with no other taking its place leaves the page before it.
    public func failed(_ error: Error, in web: WKWebView) {
        if (error as NSError).code == NSURLErrorCancelled, !web.isLoading { ended = true }
    }

    /// The load a request made now belongs to; nil once it finished, when the page asks for more by its own choice.
    var loading: Int? { ended ? nil : number }

    /// A request of load `number` never got its answer.
    func lost(in number: Int) {
        if self.number == number { lost = true }
    }

    public var whole: Bool { ended && !lost && (status ?? 200) < 400 }
}
