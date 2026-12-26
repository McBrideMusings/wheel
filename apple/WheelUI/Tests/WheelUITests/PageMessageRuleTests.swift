import Foundation
import Testing
@testable import WheelUI

/// What the phone takes from a page that posts to its script message handlers itself.
struct PageMessageRuleTests {
    @Test func aCookieWriteIsTakenOnlyFromTheLoopbackPagesTopFrame() {
        #expect(LoopbackCookies.takesScriptCookie(mainFrame: true, originScheme: "wheel-loopback"))
        #expect(LoopbackCookies.takesScriptCookie(mainFrame: true, originScheme: "Wheel-Loopback"))
        #expect(!LoopbackCookies.takesScriptCookie(mainFrame: false, originScheme: "wheel-loopback"))
        #expect(!LoopbackCookies.takesScriptCookie(mainFrame: true, originScheme: "https"))
        #expect(!LoopbackCookies.takesScriptCookie(mainFrame: false, originScheme: "https"))
    }

    @Test func aConsoleLineAPagePostsItselfIsCut() {
        let long = String(repeating: "x", count: 1_048_576)
        let decoded = BrowserConsole.decode(["time": NSNumber(value: 1), "level": "log", "text": long])
        #expect(decoded?.entry?.text.count == BrowserConsole.longestLine)
        let short = BrowserConsole.decode(["time": NSNumber(value: 1), "level": "log", "text": "hello"])
        #expect(short?.entry?.text == "hello")
    }
}
