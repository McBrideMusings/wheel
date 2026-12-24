import Foundation
import Testing
import WheelKit
@testable import WheelUI

@Suite struct RenderedProseTests {
    @Test func markersLeaveTheText() {
        let prose = RenderedProse.markdown("A **bold** and `code` word.")
        #expect(prose.text == "A bold and code word.")
        #expect(prose.runs.map(\.face) == [.strong, .code])
        #expect(prose.runs.map(\.range) == [2..<6, 11..<15])
    }

    @Test func blocksAreSeparatedByABlankLine() {
        let prose = RenderedProse.markdown("# Title\n\nFirst para.\n\nSecond para.")
        #expect(prose.text == "Title\n\nFirst para.\n\nSecond para.")
        #expect(prose.runs.first?.face == .heading(1))
    }

    @Test func listItemsKeepTheirMarkers() {
        #expect(RenderedProse.markdown("- one\n- two").text == "• one\n• two")
        #expect(RenderedProse.markdown("1. one\n2. two").text == "1. one\n2. two")
    }

    @Test func wordAndParagraphRanges() {
        let prose = RenderedProse.markdown("alpha **bravo** charlie\n\nsecond block")
        #expect(prose.text == "alpha bravo charlie\n\nsecond block")
        #expect(prose.wordRange(at: 8) == 6..<11)
        #expect(prose.wordRange(at: 11) == 6..<11)
        #expect(prose.paragraphRange(at: 3) == 0..<19)
        #expect(prose.paragraphRange(at: 30) == 21..<33)
    }

    @Test func aFileLinkCopiesAsItsPathAndAnImageAsItsSource() {
        let prose = RenderedProse.markdown("Open [a.rs](wheel-link://file?path=/w/src/a.rs&line=7) and ![](/w/s.png) now.")
        #expect(prose.text == "Open a.rs and \u{FFFC} now.")
        // Both whole: their own text. A cut through the link keeps the characters it shows.
        #expect(prose.copied(0..<prose.length) == "Open /w/src/a.rs:7 and ![](/w/s.png) now.")
        #expect(prose.copied(7..<9) == "rs")
        // A label styled inside the link is several runs and copies the path once.
        let styled = RenderedProse.markdown("See [**a** b](wheel-link://file?path=/w/x) there")
        #expect(styled.copied(0..<styled.length) == "See /w/x there")
    }

    /// A selection counts the drawn characters and copies the agent's: no arrow, a chip's words.
    @Test func drawnMarksCopyAsTheirWords() {
        let markdown = replyMarkdown(markdown: "See [docs](https://a.b) <badge color=\"green\">All passed</badge> `#ff0000` now", draft: "")
        let prose = RenderedProse.markdown(ChatRich.prepare(markdown).prose)
        #expect(prose.copied(0..<prose.length) == "See docs All passed #ff0000 now")
        #expect(prose.links.map(\.url) == ["https://a.b"])
        // The room beside inline code is drawn and never copied, and bold around it still parses.
        let code = RenderedProse.markdown(ChatRich.prepare("Run `cargo test`, then **`make`** or [`ls`](https://a.b).").prose)
        #expect(code.copied(0..<code.length) == "Run cargo test, then make or ls.")
        #expect(code.length > "Run cargo test, then make or ls.".utf16.count)
        let card = replyMarkdown(markdown: "Before\n<card>\n**Find it**\n<caption>Read the log</caption>\n</card>", draft: "")
        #expect(RenderedProse.markdown(ChatRich.prepare(unfoldTags(markdown: card)).prose).text == "Before\n\nFind it\n\nRead the log")
    }
}
