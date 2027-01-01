import Testing
@testable import WheelKit

struct HomeDropTests {
    let held = ["a", "b", "c"]

    @Test func reorderCountsWithoutTheMovedSpace() {
        #expect(HomeDrop.after("c").index(moving: "a", into: held) == 2)
        #expect(HomeDrop.before("a").index(moving: "c", into: held) == 0)
        #expect(HomeDrop.before("c").index(moving: "a", into: held) == 1)
        #expect(HomeDrop.end.index(moving: "a", into: held) == 2)
    }

    @Test func nothingChangesWhereItAlreadyIs() {
        #expect(HomeDrop.before("b").index(moving: "a", into: held) == nil)
        #expect(HomeDrop.after("a").index(moving: "b", into: held) == nil)
        #expect(HomeDrop.after("b").index(moving: "b", into: held) == nil)
        #expect(HomeDrop.end.index(moving: "c", into: held) == nil)
    }

    @Test func intoAnotherSession() {
        #expect(HomeDrop.before("b").index(moving: "x", into: held) == 1)
        #expect(HomeDrop.end.index(moving: "x", into: []) == 0)
    }
}
