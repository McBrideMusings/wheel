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

    @Test func takingATargetsPlaceLandsWhereItWas() {
        #expect(HomeDrop.taking("c", moving: "a", in: held) == .after("c"))
        #expect(HomeDrop.taking("a", moving: "c", in: held) == .before("a"))
        #expect(HomeDrop.taking("b", moving: "b", in: held) == nil)
        #expect(HomeDrop.taking("b", moving: "x", in: held) == nil)
        for moving in held {
            for (at, target) in held.enumerated() where target != moving {
                #expect(HomeDrop.taking(target, moving: moving, in: held)?.index(moving: moving, into: held) == at)
            }
        }
    }

    @Test func intoAnotherSession() {
        #expect(HomeDrop.before("b").index(moving: "x", into: held) == 1)
        #expect(HomeDrop.end.index(moving: "x", into: []) == 0)
    }
}
