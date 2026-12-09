import Foundation
import Testing
import WheelKit
@testable import WheelUI

/// `onTapGesture` and `SpatialTapGesture` read SwiftUI's `count`, and refuse what SwiftUI has no overload for.
struct TapGestureTests {
    private func json(_ s: String) -> JSONValue {
        try! JSONDecoder().decode(JSONValue.self, from: Data(s.utf8))
    }

    @Test func aTapReadsSwiftUICount() {
        #expect(paneTapCount(json(#"{"action": {"type": "t"}}"#), closure: "action") == 1)
        #expect(paneTapCount(json(#"{"count": 2, "action": {"type": "t"}}"#), closure: "action") == 2)
        #expect(paneTapCount(json(#"{"count": 0, "action": {}}"#), closure: "action") == nil, "a count below 1")
        #expect(paneTapCount(json(#"{"count": 1.5, "action": {}}"#), closure: "action") == nil, "a count that is not whole")
        #expect(paneTapCount(json(#"{"count": 2}"#), closure: "action") == nil, "no action")
        #expect(paneTapCount(json(#"{"count": 2, "action": {}}"#), closure: "onEnded") == nil, "the wrong closure")
    }

    @Test func aGestureIsOneGestureWithActionClosures() {
        #expect(paneGesture(json(#"{"DragGesture": {"onEnded": {"type": "e"}}}"#))?.0 == "DragGesture")
        #expect(paneGesture(json(#"{"DragGesture": {}, "RotateGesture": {}}"#)) == nil, "two gestures in one modifier")
        #expect(paneHasClosure(json(#"{"onChanged": {"type": "c"}}"#), ["onChanged", "onEnded"]))
        #expect(!paneHasClosure(json(#"{"minimumDistance": 4}"#), ["onChanged", "onEnded"]), "no closure")
        #expect(!paneHasClosure(json(#"{"onChanged": {"type": "c"}, "onEnded": 3}"#), ["onChanged", "onEnded"]), "a closure that is not an action")
    }
}
