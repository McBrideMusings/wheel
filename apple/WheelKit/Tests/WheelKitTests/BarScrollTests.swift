import Testing
@testable import WheelKit

struct BarScrollTests {
    private func run(_ offsets: [Double], bottom: Double = 1000) -> [Bool?] {
        var scroll = BarScroll()
        return offsets.map { scroll.moved(to: $0, top: -62, bottom: bottom) }
    }

    @Test func hidesAfterThirtyPointsDownAndShowsAfterThirtyUp() {
        #expect(run([100, 120, 131, 120, 99]) == [nil, nil, true, nil, false])
    }

    @Test func showsOnReachingTheTop() {
        #expect(run([-50, -62, -90]) == [nil, false, nil])
    }

    @Test func ignoresTheRubberBandPastTheEnd() {
        #expect(run([1000, 1060, 1000]) == [nil, nil, nil])
    }

    @Test func saysNothingForAPageThatCannotScroll() {
        #expect(run([0, 80, -80], bottom: -62) == [nil, nil, nil])
    }
}
