import Testing
@testable import WheelKit

@Test func aLineOnlyOnDiskIsRemovedAndOneOnlyInTheEditorIsAdded() {
    let rows = LineDiff.rows(onDisk: "a\nb\nc\n", yours: "a\nB\nc\n")
    #expect(rows == [.same("a"), .removed("b"), .added("B"), .same("c"), .same("")])
}

@Test func unchangedLinesFarFromAChangeCollapseToAGap() {
    let disk = (1...20).map(String.init).joined(separator: "\n")
    let mine = disk.replacingOccurrences(of: "10", with: "ten")
    let rows = LineDiff.rows(onDisk: disk, yours: mine, context: 2)
    #expect(rows.first == .gap(7))
    #expect(rows.contains(.removed("10")) && rows.contains(.added("ten")))
    #expect(rows.last == .gap(8))
}

@Test func twoEqualTextsHaveNoRows() {
    #expect(LineDiff.rows(onDisk: "x\ny", yours: "x\ny").isEmpty)
}
