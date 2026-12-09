import SwiftUI
import Testing
import WheelKit
@testable import WheelUI

/// `containerRelativeFrame`'s argument as the page's mapper reads it, the same cases the Mac's parser takes and refuses.
struct RelativeFrameTests {
    private func read(_ json: String) throws -> PaneRelativeFrame? {
        PaneRelativeFrame(try JSONDecoder().decode(JSONValue.self, from: Data(json.utf8)))
    }

    @Test func readsAxesCountSpanAndSpacing() throws {
        let r = try #require(try read(#"{"axes": ["horizontal", "vertical"], "count": 3, "span": 5, "spacing": 8}"#))
        #expect(r.axes == [.horizontal, .vertical] && r.count == 3 && r.span == 3 && r.spacing == 8 && r.alignment == .center)
        let whole = try #require(try read(#"{"axes": "horizontal", "alignment": "leading"}"#))
        #expect(whole.axes == .horizontal && whole.count == nil && whole.span == 1 && whole.alignment == .leading)
    }

    @Test func refusesWhatSwiftUICannotTake() throws {
        for bad in [#"{}"#, #"{"axes": "depth"}"#, #"{"axes": "horizontal", "count": 0}"#, #"{"axes": "vertical", "count": 1.5}"#] {
            #expect(try read(bad) == nil, "\(bad)")
        }
    }
}
