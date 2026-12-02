import Foundation
import Testing
@testable import WheelKit

struct TranscriptTests {
    @Test func mergesTextChunksAndUpdatesToolsInPlace() {
        var t = Transcript()
        t.apply(.user(turn: 1, text: "clean up"))
        t.apply(.turnStart(turn: 1))
        t.apply(.text("Look"))
        t.apply(.text("ing now."))
        t.apply(.toolCall(id: "c1", title: "rm -rf build", kind: "execute", status: "pending", content: []))
        t.apply(.text("Done."))
        t.apply(.toolUpdate(id: "c1", title: nil, status: "completed", content: nil))
        t.apply(.turnEnd(turn: 1, stopReason: "end_turn"))
        #expect(t.rows.map(\.kind) == [
            .user("clean up", queued: false),
            .agent("Looking now."),
            .tool(title: "rm -rf build", kind: "execute", status: "completed", content: []),
            .agent("Done."),
        ])
    }

    /// A tool update's exit code lands on the call's row and counts as a change to it.
    @Test func anExitCodeLandsOnItsToolRow() {
        var t = Transcript()
        t.apply(.turnStart(turn: 1))
        t.apply(.toolCall(id: "c1", title: "ls /nowhere", kind: "execute", status: "pending", content: []))
        let before = t.rows[0].revision
        #expect(t.rows[0].exitCode == nil)
        t.apply(.toolUpdate(id: "c1", title: nil, status: "failed", content: nil, exitCode: 2))
        #expect(t.rows[0].exitCode == 2)
        #expect(t.rows[0].revision != before)
        // A later update with no code keeps the one it has.
        t.apply(.toolUpdate(id: "c1", title: "ls", status: nil, content: nil))
        #expect(t.rows[0].exitCode == 2)
    }

    /// A card is a row of its own where it arrived, and it ends a thought that was open, as a reply does.
    @Test func aCardIsARowWhereItArrived() {
        var t = Transcript()
        t.apply(.turnStart(turn: 1))
        t.apply(.thought("looking"))
        t.apply(.card(.pane("p2")))
        t.apply(.text("there it is"))
        #expect(t.rows.map(\.kind) == [.thought("looking"), .card(.pane("p2")), .agent("there it is")])
        #expect(t.rows[0].open == false)
    }

    @Test func aRevisionReplacesTheStreamedEndOfTheReplyOnce() {
        var t = Transcript()
        t.apply(.text("Before. "))
        t.apply(.text("See `a.rs`, "))
        t.apply(.text("then go."))
        t.apply(.textRevised(streamed: "See `a.rs`, then go.", text: "See `/w/a.rs` , then go."))
        #expect(t.rows.map(\.kind) == [.agent("Before. See `/w/a.rs` , then go.")])
    }

    @Test func aRevisionWhoseStreamedTextIsNotTheReplysEndChangesNothing() {
        var t = Transcript()
        t.apply(.text("Hello."))
        t.apply(.textRevised(streamed: "Bye.", text: "Bye!"))
        #expect(t.rows.map(\.kind) == [.agent("Hello.")])
    }

    @Test func aThoughtRevisionReplacesTheStreamedEndOfTheThought() {
        var t = Transcript()
        t.apply(.thought("pondering `~/x`."))
        t.apply(.thoughtRevised(streamed: "pondering `~/x`.", text: "pondering `/u/x` ."))
        #expect(t.rows.map(\.kind) == [.thought("pondering `/u/x` .")])
    }

    @Test func decodesARevision() throws {
        let json = #"{"kind":"text_revised","streamed":"a,","text":"a ,"}"#
        let event = try JSONDecoder().decode(AgentEvent.self, from: Data(json.utf8))
        #expect(event == .textRevised(streamed: "a,", text: "a ,"))
    }

    @Test func mergesThoughtChunks() {
        var t = Transcript()
        t.apply(.thought("pondering "))
        t.apply(.thought("it"))
        t.apply(.text("Done."))
        t.apply(.thought("again"))
        #expect(t.rows.map(\.kind) == [
            .thought("pondering it"),
            .agent("Done."),
            .thought("again"),
        ])
    }

    @Test func aToolRowKeepsItsCallIdSoARequestCanFindIt() {
        var t = Transcript()
        t.apply(.text("working"))
        t.apply(.toolCall(id: "c1", title: "rm -rf build", kind: "execute", status: "pending", content: []))
        t.apply(.toolUpdate(id: "c1", title: nil, status: "in_progress", content: nil))
        #expect(t.rows.map(\.toolCall) == [nil, "c1"])
    }

    @Test func anUpdateWithContentReplacesTheCallsContent() {
        var t = Transcript()
        let diff = { (new: String) in ToolContent.diff(path: "src/a.rs", oldText: "one\n", newText: new) }
        t.apply(.toolCall(id: "c2", title: "Edit src/a.rs", kind: "edit", status: "pending", content: [.text("editing a.rs"), diff("two\n")]))
        #expect(t.rows.map(\.kind) == [.tool(title: "Edit src/a.rs", kind: "edit", status: "pending", content: [.text("editing a.rs"), diff("two\n")])])
        // No content in the update keeps what the row has.
        t.apply(.toolUpdate(id: "c2", title: nil, status: "in_progress", content: nil))
        #expect(t.rows.map(\.kind) == [.tool(title: "Edit src/a.rs", kind: "edit", status: "in_progress", content: [.text("editing a.rs"), diff("two\n")])])
        t.apply(.toolUpdate(id: "c2", title: nil, status: "completed", content: [diff("three\n")]))
        #expect(t.rows.map(\.kind) == [.tool(title: "Edit src/a.rs", kind: "edit", status: "completed", content: [diff("three\n")])])
        // An empty list clears it.
        t.apply(.toolUpdate(id: "c2", title: nil, status: nil, content: []))
        #expect(t.rows.map(\.kind) == [.tool(title: "Edit src/a.rs", kind: "edit", status: "completed", content: [])])
    }

    @Test func aQueuedMessageStaysBelowTheRunningTurnUntilItStarts() {
        var t = Transcript()
        t.apply(.user(turn: 1, text: "first"))
        t.apply(.turnStart(turn: 1))
        t.apply(.text("Work"))
        t.apply(.user(turn: 2, text: "second"))
        t.apply(.text("ing."))
        t.apply(.toolCall(id: "c1", title: "ls", kind: "execute", status: "pending", content: []))
        #expect(t.rows.map(\.kind) == [
            .user("first", queued: false),
            .agent("Working."),
            .tool(title: "ls", kind: "execute", status: "pending", content: []),
            .user("second", queued: true),
        ])
        t.apply(.toolUpdate(id: "c1", title: nil, status: "completed", content: nil))
        t.apply(.turnEnd(turn: 1, stopReason: "end_turn"))
        t.apply(.turnStart(turn: 2))
        t.apply(.text("Next."))
        #expect(t.rows.map(\.kind) == [
            .user("first", queued: false),
            .agent("Working."),
            .tool(title: "ls", kind: "execute", status: "completed", content: []),
            .user("second", queued: false),
            .agent("Next."),
        ])
    }

    @Test func aRetractedQueuedMessageLeavesTheQueueInOrder() {
        var t = Transcript()
        t.apply(.user(turn: 1, text: "first"))
        t.apply(.turnStart(turn: 1))
        t.apply(.text("Working"))
        for (turn, text) in [(2, "a"), (3, "b"), (4, "c")] { t.apply(.user(turn: UInt64(turn), text: text)) }
        #expect(t.queuedMessages.map(\.turn) == [2, 3, 4])
        t.apply(.retract(turn: 3))
        #expect(t.queuedMessages == [QueuedMessage(turn: 2, text: "a"), QueuedMessage(turn: 4, text: "c")])
        #expect(t.rows.map(\.kind) == [.user("first", queued: false), .agent("Working"), .user("a", queued: true), .user("c", queued: true)])
    }

    @Test func aQueuedReloadWaitsInTheQueueUntilItsRetract() throws {
        var t = Transcript()
        t.apply(.user(turn: 1, text: "first"))
        t.apply(.turnStart(turn: 1))
        t.apply(.user(turn: 2, text: "before"))
        let json = Data(#"{"kind":"reload","turn":3,"text":"Reload with CLAUDE_CONFIG_DIR=~/.claude-work"}"#.utf8)
        t.apply(try JSONDecoder().decode(AgentEvent.self, from: json))
        t.apply(.text("Working"))
        #expect(t.queuedMessages.map(\.turn) == [2, 3])
        #expect(t.rows.map(\.kind) == [
            .user("first", queued: false), .agent("Working"),
            .user("before", queued: true), .user("Reload with CLAUDE_CONFIG_DIR=~/.claude-work", queued: true),
        ])
        #expect(t.rows.map(\.reload) == [false, false, false, true])
        t.apply(.retract(turn: 3))
        #expect(t.queuedMessages.map(\.turn) == [2])
    }

    @Test func aMessageIsUnanswerableOnlyUntilTheAgentsFirstEvent() {
        var t = Transcript()
        t.apply(.user(turn: 1, text: "first"))
        #expect(t.unansweredTurn == nil)
        t.apply(.turnStart(turn: 1))
        #expect(t.unansweredTurn == 1)
        t.apply(.retract(turn: 1))
        #expect(t.rows.isEmpty && t.unansweredTurn == nil)
        t.apply(.user(turn: 2, text: "second"))
        t.apply(.turnStart(turn: 2))
        t.apply(.thought("hm"))
        #expect(t.unansweredTurn == nil)
        t.apply(.retract(turn: 2))
        #expect(t.rows.map(\.kind) == [.user("second", queued: false), .thought("hm")])
    }

    @Test func aNoticeIsALineOfItsOwnAndAnswersNothing() {
        var t = Transcript()
        t.apply(.user(turn: 1, text: "build"))
        t.apply(.turnStart(turn: 1))
        t.apply(.notice("Background command \"build\" completed (exit code 0)"))
        #expect(t.unansweredTurn == 1)
        t.apply(.text("Done"))
        #expect(t.rows.map(\.kind) == [.user("build", queued: false), .notice("Background command \"build\" completed (exit code 0)"), .agent("Done")])
        #expect(!t.rows.contains { if case .user(let text, _) = $0.kind { text.contains("task-notification") } else { false } })
    }

    @Test func aTurnStartForAnUnknownTurnChangesNothing() {
        var t = Transcript()
        t.apply(.user(turn: 2, text: "waiting"))
        t.apply(.turnStart(turn: 9))
        t.apply(.text("hi"))
        #expect(t.rows.map(\.kind) == [.agent("hi"), .user("waiting", queued: true)])
    }

    @Test func aTurnThatDidNotFinishLeavesANotice() {
        var t = Transcript()
        t.apply(.turnEnd(turn: 2, stopReason: "cancelled"))
        t.apply(.error(turn: nil, message: "the agent exited; restarting it"))
        #expect(t.rows.map(\.kind) == [.notice("Turn ended: Cancelled"),.error("the agent exited; restarting it")])
    }

    @Test func aPlanUpdateReplacesThePlanWhereverItSits() {
        var t = Transcript()
        t.apply(.plan([PlanEntry(content: "read", status: "pending"), PlanEntry(content: "edit", status: "pending")]))
        t.apply(.toolCall(id: "c1", title: "Read a.rs", kind: "read", status: "completed", content: []))
        t.apply(.text("Read it."))
        t.apply(.plan([PlanEntry(content: "read", status: "completed"), PlanEntry(content: "edit", status: "in_progress")]))
        #expect(t.rows.count == 3)
        #expect(t.rows[0].kind == .plan([PlanEntry(content: "read", status: "completed"), PlanEntry(content: "edit", status: "in_progress")]))
    }

    @Test func anUpdateForAnUnknownToolIsIgnored() {
        var t = Transcript()
        t.apply(.toolUpdate(id: "nope", title: "x", status: "completed", content: nil))
        #expect(t.rows.isEmpty)
    }

    @Test func resetReplacesEverything() {
        var t = Transcript()
        t.apply(.user(turn: 1, text: "old"))
        t.reset([AgentEvent.user(turn: 5, text: "new"), .turnStart(turn: 5), .text("hi")].map { StampedEvent($0) }, daemonNow: Date())
        #expect(t.rows.map(\.kind) == [.user("new", queued: false), .agent("hi")])
    }

    @Test func aRowsRevisionCountsEachChangeToItsKindAndOnlyThatRow() {
        var t = Transcript()
        t.apply(.user(turn: 1, text: "go"))
        t.apply(.turnStart(turn: 1))
        t.apply(.text("a"))
        let user = t.rows[0].revision
        let before = t.rows[1].revision
        t.apply(.text("b"))
        #expect(t.rows[1].revision > before)
        #expect(t.rows[0].revision == user)
        #expect(t.rows[1].kind == .agent("ab"))
    }

    /// The daemon's clock runs 30 s behind this client's: a tool that has run 5 s still reads 5 s.
    @Test func aRunningTimerFollowsTheDaemonsClock() {
        let daemonNow = Date(timeIntervalSince1970: 1_000)
        let received = daemonNow + 30
        var t = Transcript()
        t.reset([StampedEvent(.toolCall(id: "a", title: "ls", kind: "execute", status: "in_progress", content: []), at: daemonNow - 5)],
                daemonNow: daemonNow, received: received)
        #expect(t.rows[0].elapsed(now: received) == 5)
        t.apply(StampedEvent(.toolUpdate(id: "a", title: nil, status: "completed", content: nil), at: daemonNow + 2))
        #expect(t.rows[0].elapsed(now: received + 99) == 7)
    }

    /// A tool runs from its call to its final status; a thought from its first chunk to the next
    /// event of its turn; a turn that ends stops whatever was still running.
    @Test func toolsAndThoughtsCarryHowLongTheyRan() {
        let t0 = Date(timeIntervalSince1970: 1_000)
        var t = Transcript()
        t.apply(.user(turn: 1, text: "go"), at: t0)
        t.apply(.turnStart(turn: 1), at: t0)
        t.apply(.thought("hmm"), at: t0 + 1)
        t.apply(.thought(" more"), at: t0 + 2)
        t.apply(.toolCall(id: "a", title: "ls", kind: "execute", status: "pending", content: []), at: t0 + 4)
        let thought = t.rows[1], tool = t.rows[2]
        #expect(thought.kind == .thought("hmm more") && !thought.open && thought.elapsed(now: t0 + 99) == 3)
        #expect(tool.open && tool.elapsed(now: t0 + 6.5) == 2.5)
        t.apply(.toolUpdate(id: "a", title: nil, status: "in_progress", content: nil), at: t0 + 5)
        #expect(t.rows[2].open)
        t.apply(.toolUpdate(id: "a", title: nil, status: "completed", content: nil), at: t0 + 7)
        #expect(!t.rows[2].open && t.rows[2].elapsed(now: t0 + 99) == 3)
        t.apply(.toolCall(id: "b", title: "sleep", kind: "execute", status: "pending", content: []), at: t0 + 8)
        t.apply(.turnEnd(turn: 1, stopReason: "cancelled"), at: t0 + 9)
        #expect(!t.rows[3].open && t.rows[3].elapsed(now: t0 + 99) == 1)
        // Replayed history has no times: it still closes, and says nothing about duration.
        var replayed = Transcript()
        replayed.reset([AgentEvent.toolCall(id: "c", title: "ls", kind: "execute", status: "pending", content: []),
                        .turnEnd(turn: 1, stopReason: "end_turn")].map { StampedEvent($0) }, daemonNow: Date())
        #expect(!replayed.rows[0].open && replayed.rows[0].elapsed(now: t0) == nil)
    }

    /// A call that reuses an id (replayed history) must not leave the earlier row running.
    @Test func aReusedToolCallIdClosesTheEarlierRow() {
        var t = Transcript()
        t.apply(.toolCall(id: "c1", title: "ls", kind: "execute", status: "pending", content: []))
        t.apply(.toolCall(id: "c1", title: "ls", kind: "execute", status: "pending", content: []))
        #expect(t.rows.count == 2)
        #expect(t.rows.filter(\.open).count == 1 && !t.rows[0].open && t.rows[1].open)
        t.apply(.toolUpdate(id: "c1", title: nil, status: "completed", content: nil))
        #expect(t.rows.filter(\.open).isEmpty)
    }

    private func replay(_ events: [AgentEvent]) -> Transcript {
        var t = Transcript()
        for event in events { t.apply(event) }
        return t
    }

    private static let sevenCalls: [AgentEvent] = [
        .user(turn: 1, text: "go"), .turnStart(turn: 1), .thought("hm"),
        .toolCall(id: "1", title: "ls", kind: "execute", status: "completed", content: []),
        .toolCall(id: "2", title: "a", kind: "read", status: "completed", content: []),
        .toolCall(id: "3", title: "b", kind: "read", status: "completed", content: []),
        .toolCall(id: "4", title: "e", kind: "edit", status: "completed", content: [
            .diff(path: "x.txt", oldText: "one\ntwo\n", newText: "one\nTWO\nthree\n")]),
        .toolCall(id: "5", title: "f", kind: "edit", status: "completed", content: [
            .diff(path: "y.txt", oldText: nil, newText: "new\n")]),
        .toolCall(id: "6", title: "g", kind: "search", status: "completed", content: []),
        .toolCall(id: "7", title: "h", kind: "fetch", status: "completed", content: []),
        .text("done"), .turnEnd(turn: 1, stopReason: "end_turn"),
    ]

    /// With the defaults a turn is one work line holding every call and the thought, then the reply
    /// and the card of the files it edited.
    @Test func aTurnIsOneWorkLineThenTheReplyThenTheEditsCard() {
        let t = replay(Self.sevenCalls)
        #expect(Transcript.items(t.rows) == [.row(0), .work(Array(1...8)), .row(9), .edits(1..<10)])
        let files = Edits.files(in: Array(t.rows))
        #expect(files.map(\.path) == ["x.txt", "y.txt"])
        #expect(files.map(\.added) == [2, 1] && files.map(\.removed) == [1, 0])
        #expect(Edits.title(count: files.count) == "Edited 2 files")
    }

    private func files(_ n: Int) -> [TurnEditedFile] {
        (1...n).map { TurnEditedFile(path: "f\($0).go", added: 2, removed: 1, changes: []) }
    }

    /// Up to `shown` files the card lists every one and has no fold row; past it, the first `shown`
    /// and one row counting the rest with their lines.
    @Test func theEditsCardFoldsPastTheShownFiles() {
        for n in [1, 3] {
            let fold = Edits.fold(files(n), shown: 3, all: false)
            #expect(fold.listed.count == n && fold.rest == nil)
        }
        let four = Edits.fold(files(4), shown: 3, all: false)
        #expect(four.listed.map(\.path) == ["f1.go", "f2.go", "f3.go"] && four.rest?.count == 1)
        #expect(Edits.moreLabel(count: 1) == "… 1 more file")
        let twenty = Edits.fold(files(20), shown: 3, all: false)
        #expect(twenty.listed.count == 3 && twenty.rest?.count == 17 && twenty.rest?.added == 34 && twenty.rest?.removed == 17)
        #expect(Edits.moreLabel(count: 17) == "… 17 more files")
        let all = Edits.fold(files(20), shown: 3, all: true)
        #expect(all.listed.count == 20 && all.rest == nil)
        let one = Edits.fold(files(20), shown: 1, all: false)
        #expect(one.listed.count == 1 && one.rest?.count == 19)
    }

    @Test func runsAndEachAndNoCardAndHiddenThoughts() {
        let t = replay(Self.sevenCalls)
        var layout = TranscriptLayout()
        layout.tools = .runs
        #expect(Transcript.items(t.rows, layout: layout) == [.row(0), .row(1), .tools(Array(2...8)), .row(9), .edits(1..<10)])
        layout.tools = .each
        layout.editsCard = false
        #expect(Transcript.items(t.rows, layout: layout) == (0...9).map { .row($0) })
        layout.thinking = .hidden
        #expect(Transcript.items(t.rows, layout: layout) == [0, 2, 3, 4, 5, 6, 7, 8, 9].map { .row($0) })
        layout.tools = .turn
        #expect(Transcript.items(t.rows, layout: layout) == [.row(0), .work(Array(2...8)), .row(9)])
        // A running turn has no card yet.
        #expect(!Transcript.items(Array(t.rows[0..<8]), busy: true).contains { if case .edits = $0 { true } else { false } })
    }

    /// Every message the agent writes is drawn in the main chat; only the work between messages
    /// folds, one section per stretch, including the stretch before the first and after the last.
    @Test func eachMessageStandsOutsideTheWorkSectionsAroundIt() {
        let t = replay([
            .user(turn: 1, text: "go"), .turnStart(turn: 1),
            .toolCall(id: "1", title: "ls", kind: "execute", status: "completed", content: []),
            .text("Found a 33 GB rip. Now checking."),
            .thought("hm"),
            .toolCall(id: "2", title: "a", kind: "read", status: "completed", content: []),
            .text("The full answer."),
            .toolCall(id: "3", title: "hook fix", kind: "execute", status: "completed", content: []),
            .text("Still stands."), .turnEnd(turn: 1, stopReason: "end_turn"),
        ])
        #expect(Transcript.items(t.rows) == [.row(0), .work([1]), .row(2), .work([3, 4]), .row(5), .work([6]), .row(7)])
        var layout = TranscriptLayout()
        layout.thinking = .hidden
        #expect(Transcript.items(t.rows, layout: layout) == [.row(0), .work([1]), .row(2), .work([4]), .row(5), .work([6]), .row(7)])
    }

    /// A plan the agent shows the person is drawn in the main chat between two sections, and
    /// thoughts that are hidden make no empty section.
    @Test func aPlanSplitsSectionsAndHiddenThoughtsMakeNone() {
        let t = replay([
            .user(turn: 1, text: "go"), .turnStart(turn: 1),
            .toolCall(id: "1", title: "ls", kind: "execute", status: "completed", content: []),
            .plan([PlanEntry(content: "step", status: "pending")]),
            .toolCall(id: "2", title: "a", kind: "read", status: "completed", content: []),
            .text("hi"), .thought("hm"), .turnEnd(turn: 1, stopReason: "end_turn"),
        ])
        #expect(Transcript.items(t.rows) == [.row(0), .work([1]), .row(2), .work([3]), .row(4), .work([5])])
        var layout = TranscriptLayout()
        layout.thinking = .hidden
        #expect(Transcript.items(t.rows, layout: layout) == [.row(0), .work([1]), .row(2), .work([3]), .row(4)])
    }

    @Test func aRunReadsAsWordsFromItsKinds() {
        let t = replay(Self.sevenCalls)
        #expect(ToolWords.summary(of: Array(t.rows[2...3])) == "Ran 1 command, read 1 file")
        #expect(ToolWords.summary(of: Array(t.rows[2...6])) == "Ran 1 command, read 2 files, edited 2 files")
    }

    // MARK: the running turn

    @Test func aBusyAgentsTurnIsLiveFromItsMessageUntilItEnds() {
        var t = Transcript()
        #expect(t.liveTurn(busy: true) == nil)
        t.apply(.user(turn: 1, text: "go"))
        // Sent, not yet started: the queued message is the turn about to run.
        #expect(t.liveTurn(busy: true) == 0)
        #expect(t.liveTurn(busy: false) == nil)
        t.apply(.turnStart(turn: 1))
        #expect(t.activity(ofTurnAt: 0) == .waitingForModel)
        t.apply(.thought("hm"))
        #expect(t.activity(ofTurnAt: 0) == .thinking)
        t.apply(.toolCall(id: "1", title: "ls", kind: "execute", status: "in_progress", content: []))
        #expect(t.activity(ofTurnAt: 0).name == "tool")
        t.apply(.toolUpdate(id: "1", title: nil, status: "completed", content: nil))
        #expect(t.activity(ofTurnAt: 0) == .waitingForModel)
        t.apply(.text("done"))
        #expect(t.activity(ofTurnAt: 0) == .writing)
        #expect(t.liveTurn(busy: true) == 0)
        t.apply(.turnEnd(turn: 1, stopReason: "end_turn"))
        #expect(t.liveTurn(busy: true) == nil)
        #expect(t.rows[0].turnDone && !t.rows[0].turnStopped)
    }

    @Test func aMessageQueuedBehindARunningTurnIsNotTheLiveOne() {
        var t = Transcript()
        t.apply(.user(turn: 1, text: "one"))
        t.apply(.turnStart(turn: 1))
        t.apply(.user(turn: 2, text: "two"))
        #expect(t.liveTurn(busy: true) == 0)
    }

    @Test func aTurnStoppedByThePersonSaysSo() {
        var t = Transcript()
        let start = Date(timeIntervalSince1970: 100)
        t.apply(.user(turn: 1, text: "go"), at: start)
        t.apply(.turnStart(turn: 1), at: start)
        t.apply(.turnEnd(turn: 1, stopReason: "cancelled"), at: start.addingTimeInterval(11))
        #expect(t.rows[0].turnStopped)
        #expect(t.rows[0].turnEnded == start.addingTimeInterval(11))
    }
}
