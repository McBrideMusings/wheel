import Foundation
import Testing
@testable import WheelKit

struct PaneStatusTests {
    private let listing = #"{"ev":"status","req":1,"version":"x","log_path":"/l","uptime_secs":3,"terms":[],"perms":[],"agents":[],"spaces":[{"id":"s1","name":"tmp","cwd":"/tmp","focus":"p1","status":{"kind":"needs_you","waiting":2},"root":{"node":"split","id":"x1","axis":"horizontal","ratio":0.5,"a":{"node":"pane","id":"p1","kind":"agent","agent":"w1","harness":"claude","status":{"kind":"needs_you","waiting":2}},"b":{"node":"pane","id":"p2","kind":"agent","agent":"w2","harness":"claude","status":{"kind":"working"}}}}]}"#

    @Test func readsEveryPaneAndSpaceStatusFromTheListing() throws {
        guard case let .status(_, _, _, _, _, _, spaces, _, _, _, _, _, _, _) = try ServerMsg.decode(listing) else { Issue.record("wrong case"); return }
        #expect(spaces[0].status == .needsYou(waiting: 2))
        #expect(spaces[0].paneStatuses == ["p1": .needsYou(waiting: 2), "p2": .working()])
        // Status is not part of what a pane is.
        #expect(spaces[0].root.panes.map(\.id) == ["p1", "p2"])
    }

    @Test func aWorkingStatusCarriesItsProgress() throws {
        let status = try JSONDecoder().decode(PaneStatus.self, from: Data(#"{"kind":"working","progress":40}"#.utf8))
        #expect(status == .working(progress: 40))
        #expect(status.label == "Working, 40%")
        #expect(status.rank == .working)
        #expect(PaneStatus.working().label == "Working")
    }

    @Test func aWaitingStatusCarriesItsReason() throws {
        guard case let .statusChanged(_, _, status, spaceStatus) = try ServerMsg.decode(
            #"{"ev":"status_changed","space":"s1","pane":"p2","status":{"kind":"needs_you","waiting":1,"reason":"Bash: make test"},"space_status":{"kind":"needs_you","waiting":1,"reason":"Bash: make test"}}"#
        ) else { Issue.record("wrong case"); return }
        #expect(status == .needsYou(waiting: 1, reason: "Bash: make test"))
        #expect(status?.reason == "Bash: make test")
        #expect(status?.label == "Needs you: Bash: make test")
        #expect(status?.caption == "Bash: make test")
        #expect(PaneStatus.needsYou(waiting: 1).caption == "1 waiting")
        #expect(spaceStatus?.reason == "Bash: make test")
        #expect(PaneStatus.needsYou(waiting: 2).label == "Needs you, 2 waiting")
    }

    @Test func aLayoutWithoutStatusesHasNone() throws {
        let text = #"{"ev":"spaces","spaces":[{"id":"s1","name":"tmp","cwd":"/tmp","focus":"p1","root":{"node":"pane","id":"p1","kind":"empty"}}]}"#
        guard case let .spaces(spaces, _) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        #expect(spaces[0].status == nil)
        #expect(spaces[0].paneStatuses.isEmpty)
    }

    @Test func aStatusThisBuildCannotReadIsNoStatus() throws {
        let text = #"{"ev":"spaces","spaces":[{"id":"s1","name":"tmp","cwd":"/tmp","focus":"p1","status":{"kind":"sleeping"},"root":{"node":"pane","id":"p1","kind":"empty","status":{"kind":"sleeping"}}}]}"#
        guard case let .spaces(spaces, _) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        #expect(spaces[0].status == nil)
        #expect(spaces[0].paneStatuses.isEmpty)
    }

    @Test func statusChangedAppliesToThePaneAndItsSpace() throws {
        guard case let .statusChanged(space, pane, status, spaceStatus) = try ServerMsg.decode(
            #"{"ev":"status_changed","space":"s1","pane":"p2","status":{"kind":"stopped"},"space_status":{"kind":"stopped"}}"#
        ) else { Issue.record("wrong case"); return }
        #expect(space == "s1")
        #expect(pane == "p2")
        #expect(status == .stopped)
        #expect(spaceStatus == .stopped)
        let before = SpaceInfo(id: "s1", name: "s1", cwd: "/tmp", root: .pane(id: "p2", kind: .empty), focus: "p2",
                               status: .working(), paneStatuses: ["p2": .working()])
        let after = before.applying(pane: pane, status: status, spaceStatus: spaceStatus)
        #expect(after.status == .stopped)
        #expect(after.paneStatuses == ["p2": .stopped])
        // A closed pane changes only the space.
        let closed = after.applying(pane: nil, status: nil, spaceStatus: nil)
        #expect(closed.status == nil)
        #expect(closed.paneStatuses == ["p2": .stopped])
    }

    @Test func aLayoutBroadcastKeepsTheStatusesOfPanesStillThere() {
        let old = SpaceInfo(id: "s1", name: "s1", cwd: "/tmp",
                            root: .split(id: "x1", axis: .horizontal, ratio: 0.5, a: .pane(id: "p1", kind: .empty), b: .pane(id: "p2", kind: .empty)),
                            focus: "p1", status: .idle, paneStatuses: ["p1": .idle, "p2": .idle])
        let new = SpaceInfo(id: "s1", name: "s1", cwd: "/tmp", root: .pane(id: "p1", kind: .empty), focus: "p1")
        let kept = new.keepingStatuses(of: old)
        #expect(kept.status == .idle)
        #expect(kept.paneStatuses == ["p1": .idle])
    }

    @Test func dotsSettingRoundTrips() {
        #expect(StatusRank.listed("needs_you, stopped") == [.needsYou, .stopped])
        #expect(StatusRank.listed("") == [])
        #expect(StatusRank.listed("nope,idle") == [.idle])
        #expect(StatusRank.setting([.idle, .needsYou]) == "needs_you,idle")
    }

    @Test func aSpaceDrawsOneMarkPerAgentMostUrgentFirstAndCountsTheRest() {
        func pane(_ n: Int) -> Node { .pane(id: "p\(n)", kind: .empty) }
        let root = Node.split(id: "x", axis: .horizontal, ratio: 0.5, a: pane(1), b: .split(id: "y", axis: .horizontal, ratio: 0.5, a: pane(2), b: .split(id: "z", axis: .horizontal, ratio: 0.5, a: pane(3), b: .split(id: "w", axis: .horizontal, ratio: 0.5, a: pane(4), b: .split(id: "v", axis: .horizontal, ratio: 0.5, a: pane(5), b: pane(6))))))
        let space = SpaceInfo(id: "s1", name: "s1", cwd: "/tmp", root: root, focus: "p1", status: .needsYou(waiting: 1),
                              paneStatuses: ["p1": .idle, "p2": .working(), "p3": .needsYou(waiting: 1), "p4": .working(), "p5": .stopped, "p6": .idle])
        let all = space.agentStatuses(shown: Set(StatusRank.allCases))
        #expect(all.marks == [.needsYou(waiting: 1), .stopped, .working(), .working()])
        #expect(all.more == 2)
        let noIdle = space.agentStatuses(shown: [.needsYou, .stopped, .working])
        #expect(noIdle.marks.count == 4 && noIdle.more == 0)
        #expect(space.agentStatuses(shown: []).marks.isEmpty)
    }
}

struct PaneSiteTests {
    private let text = #"{"ev":"spaces","spaces":[{"id":"s1","name":"tmp","cwd":"/tmp","root":{"node":"pane","id":"p1","kind":"empty"},"popped":[{"node":"split","id":"x1","axis":"vertical","ratio":0.5,"a":{"node":"pane","id":"p2","kind":"empty"},"b":{"node":"pane","id":"p3","kind":"empty"}},{"node":"pane","id":"p4","kind":"empty"}],"backgrounded":[{"node":"pane","id":"p5","kind":"agent","agent":"w1","harness":"claude","status":{"kind":"needs_you","waiting":1}}]}]}"#

    @Test func decodesPoppedTreesAndBackgroundedPanes() throws {
        guard case let .spaces(spaces, _) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        let space = spaces[0]
        #expect(space.popped.count == 2)
        #expect(space.popped[0].panes.map(\.id) == ["p2", "p3"])
        #expect(space.backgrounded.map(\.id) == ["p5"])
        #expect(space.root.panes.map(\.id) == ["p1"])
        #expect(space.allPanes.map(\.id) == ["p1", "p2", "p3", "p4", "p5"])
        #expect(["p1", "p3", "p4", "p5", "p9"].map(space.site(of:)) == [.grid, .popped, .popped, .backgrounded, nil])
        // A backgrounded pane that needs the person still shows its status.
        #expect(space.paneStatuses == ["p5": .needsYou(waiting: 1)])
    }

    @Test func treeHoldingNamesTheGridThePoppedWindowOrTheTrayLeaf() throws {
        guard case let .spaces(spaces, _) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        let space = spaces[0]
        #expect(space.tree(holding: "p1")?.panes.map(\.id) == ["p1"])
        #expect(space.tree(holding: "p3")?.panes.map(\.id) == ["p2", "p3"])
        #expect(space.tree(holding: "p5")?.panes.map(\.id) == ["p5"])
        #expect(space.tree(holding: "p9") == nil)
    }

    @Test func aSpaceWithNoneIsAsBefore() throws {
        let plain = #"{"ev":"spaces","spaces":[{"id":"s1","name":"tmp","cwd":"/tmp","root":{"node":"pane","id":"p1","kind":"empty"}}]}"#
        guard case let .spaces(spaces, _) = try ServerMsg.decode(plain) else { Issue.record("wrong case"); return }
        #expect(spaces[0].popped.isEmpty && spaces[0].backgrounded.isEmpty)
    }

    @Test func aLayoutBroadcastKeepsTheStatusOfABackgroundedPane() throws {
        guard case let .spaces(spaces, _) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        var fresh = spaces[0]
        fresh.paneStatuses = [:]
        #expect(fresh.keepingStatuses(of: spaces[0]).paneStatuses == ["p5": .needsYou(waiting: 1)])
    }

    @Test func aLayoutBroadcastKeepsAFocusOffTheGrid() throws {
        guard case let .spaces(spaces, _) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        var was = spaces[0]
        // A popped or backgrounded focus stays while the new layout holds it anywhere.
        for pane in ["p3", "p5"] {
            was.focus = pane
            #expect(was.focusKept(in: spaces[0]) == pane)
        }
        // A pane gone from the space gives way to the grid pane where it was.
        was.focus = "p9"
        #expect(was.focusKept(in: spaces[0]) == "p1")
    }
}
