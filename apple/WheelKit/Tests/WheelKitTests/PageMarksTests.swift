import Testing
@testable import WheelKit

struct PageMarksTests {
    @Test func aPageIsBehindOnceForEachMarkItMissed() {
        var marks = PageMarks()
        // `#expect` cannot call a mutating method, so each answer is read first.
        let first = marks.listed(["p1": 5])
        #expect(first == ["p1"], "the first list: the caller holds no view yet, or one older than it")
        let unmoved = marks.listed(["p1": 5])
        #expect(unmoved.isEmpty, "nothing moved")

        // Told live, then listed again on the next connection.
        let live = marks.told("p1", mark: 6)
        #expect(live)
        let again = marks.told("p1", mark: 6)
        #expect(!again, "one mark loads a page once")
        let reconnected = marks.listed(["p1": 6])
        #expect(reconnected.isEmpty)

        let missed = marks.listed(["p1": 8, "p2": 8])
        #expect(missed == ["p1", "p2"])
        let beside = marks.told("p2", mark: 8)
        #expect(!beside, "the message sent beside the status that listed it")

        // A wheeld that keeps no marks lists none and sends 0.
        let none = marks.listed([:])
        #expect(none.isEmpty)
        for _ in 0..<2 {
            let unmarked = marks.told("p1", mark: 0)
            #expect(unmarked)
        }
    }
}
