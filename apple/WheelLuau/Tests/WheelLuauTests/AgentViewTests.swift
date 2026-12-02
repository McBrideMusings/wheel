import Foundation
import Testing
import WheelKit
@testable import WheelLuau

/// The built-in agent view (`daemon/plugins/agent`) run through the pane runtime against fake feeds.
@Suite struct AgentViewTests {
    static let package = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()
        .appendingPathComponent("daemon/plugins/agent")

    static func modules() throws -> [String: String] {
        var out: [String: String] = [:]
        let lib = package.appendingPathComponent("lib")
        for name in try FileManager.default.contentsOfDirectory(atPath: lib.path) where name.hasSuffix(".luau") {
            out["lib/\(name)"] = try String(contentsOf: lib.appendingPathComponent(name), encoding: .utf8)
        }
        return out
    }

    static func json(_ text: String) throws -> JSONValue {
        try JSONDecoder().decode(JSONValue.self, from: Data(text.utf8))
    }

    static func texts(_ node: PaneNode) -> [String] {
        var out: [String] = []
        if case let .string(t)? = node.props["text"] { out.append(t) }
        for child in node.children { out += texts(child) }
        return out
    }

    static let transcript = """
    {"agent":"claude-1","events":[
      {"kind":"turn_start","turn":1,"seq":0},
      {"kind":"user","turn":1,"text":"fix the bug","seq":1},
      {"kind":"text","text":"On it.","seq":2},
      {"kind":"thought","text":"look at a.rs first","seq":3},
      {"kind":"tool_call","id":"c1","title":"Edit a.rs","tool_kind":"edit","status":"pending","content":[],"seq":4},
      {"kind":"tool_update","id":"c1","status":"completed","content":[
        {"type":"diff","path":"a.rs","old_text":"one\\ntwo\\nthree","new_text":"one\\n2\\nthree"},
        {"type":"text","text":"ok"}],"seq":5},
      {"kind":"plan","entries":[{"content":"write test","status":"pending"},{"content":"fix","status":"completed"}],"seq":6},
      {"kind":"error","message":"boom","seq":7},
      {"kind":"turn_end","turn":1,"stop_reason":"end_turn","seq":8}
    ]}
    """

    @Test func theAgentViewDrawsEveryEventKindAndSendsTheDraft() throws {
        var actions: [(String, JSONValue)] = []
        let events = try Self.json(Self.transcript)
        let status = try Self.json(#"{"agent":"claude-1","state":{"phase":"busy","queued":2}}"#)
        let requests = try Self.json(#"{"agent":"claude-1","requests":[{"id":"r1","agent":"claude-1","title":"Edit a.rs","tool_call":"c1","options":[]}]}"#)
        let host = PaneRuntime.Host(
            feed: { name, params in
                #expect(params == .object(["agent": .string("p3")]))
                switch name {
                case "wheel.agent.transcript": return PaneRuntime.FeedRead(value: events)
                case "wheel.agent.status": return PaneRuntime.FeedRead(value: status)
                case "wheel.agent.requests": return PaneRuntime.FeedRead(value: requests)
                default: return PaneRuntime.FeedRead(value: .null)
                }
            },
            action: { name, args in actions.append((name, args)) })
        let source = try String(contentsOf: Self.package.appendingPathComponent("main.luau"), encoding: .utf8)
        let runtime = try PaneRuntime(source: source, modules: Self.modules(), host: host)
        let data: JSONValue = .object(["pane": .string("p3"), "space": .string("s1")])
        let tree = try runtime.view(data)
        #expect(tree.children.count == 4)
        let list = tree.children[1]
        #expect(list.component == "List")
        // user, text, thought, tool card, plan, error
        #expect(list.children.count == 6)
        #expect(list.props["scrollTo"] == .number(6))
        let all = Self.texts(list)
        #expect(all.contains("fix the bug"))
        #expect(all.contains("On it."))
        #expect(all.contains("Waiting for permission"))
        #expect(all.contains("- two"))
        #expect(all.contains("+ 2"))
        #expect(all.contains("☑ fix"))
        #expect(all.contains("boom"))
        let header = Self.texts(tree.children[0])
        #expect(header.contains("p3") && header.contains("busy") && header.contains("2 queued"))

        try runtime.send(.object(["type": .string("draft"), "value": .string("hi")]))
        try runtime.send(.object(["type": .string("send")]))
        #expect(actions.count == 1)
        #expect(actions[0].0 == "wheel.agent.send")
        #expect(actions[0].1 == .object(["agent": .string("p3"), "text": .string("hi")]))
        let note = try #require(tree.children[3].handle)
        #expect(try runtime.flush().ops.contains(.set(node: note, prop: "text", value: .string("Sending…"))))
        // the send's result clears the sending note; an error shows in the fixed line
        try runtime.send(.object(["action": .string("wheel.agent.send"), "error": .string("agent is gone")]))
        #expect(try runtime.flush().ops.contains(.set(node: note, prop: "text", value: .string("agent is gone"))))
        #expect(runtime.viewRuns == 1)
        // an empty draft sends nothing
        try runtime.send(.object(["type": .string("draft"), "value": .string("   ")]))
        try runtime.send(.object(["type": .string("send")]))
        #expect(actions.count == 1)
    }

    @Test func anEmptyTranscriptDrawsOneRow() throws {
        let host = PaneRuntime.Host(feed: { _, _ in PaneRuntime.FeedRead(value: .null) })
        let source = try String(contentsOf: Self.package.appendingPathComponent("main.luau"), encoding: .utf8)
        let runtime = try PaneRuntime(source: source, modules: Self.modules(), host: host)
        let tree = try runtime.view(.object(["pane": .string("p3")]))
        #expect(tree.children[1].children.count == 1)
        #expect(Self.texts(tree.children[1]) == ["Give this agent a task."])
        #expect(tree.children[1].props["scrollTo"] == .number(1))
    }

    @Test func aLargeDiffIsNotDiffedAndALongTextIsCapped() throws {
        let big = (1...401).map(String.init).joined(separator: "\\n")
        let long = (1...30).map { "line \($0)" }.joined(separator: "\\n")
        let events = try Self.json("""
        {"agent":"a","events":[
          {"kind":"tool_call","id":"c","seq":0,"title":"t","tool_kind":"edit","status":"completed","content":[
            {"type":"diff","path":"big.txt","old_text":"\(big)","new_text":"x"},
            {"type":"text","text":"\(long)"}]}]}
        """)
        let host = PaneRuntime.Host(feed: { name, _ in
            PaneRuntime.FeedRead(value: name == "wheel.agent.transcript" ? events : .null)
        })
        let source = try String(contentsOf: Self.package.appendingPathComponent("main.luau"), encoding: .utf8)
        let runtime = try PaneRuntime(source: source, modules: Self.modules(), host: host)
        let all = Self.texts(try runtime.view(.object(["pane": .string("p3")])).children[1])
        #expect(all.contains("diff too large: 401 lines"))
        #expect(all.contains { $0.hasSuffix("… 10 more lines") && $0.hasPrefix("line 1\n") })
    }

    @Test func aLongSessionOfToolCardsStaysInsideTheValueLimit() throws {
        // 300 cards of 12 diffs, each changing every other line of 60, so each diff draws about 60 runs: far over the
        // runtime's 100,000 values if every row were drawn.
        let old = (1...60).map(String.init).joined(separator: "\n")
        let new = (1...60).map { $0 % 2 == 0 ? "x\($0)" : String($0) }.joined(separator: "\n")
        let diff: [String: Any] = ["type": "diff", "path": "f", "old_text": old, "new_text": new]
        let cards: [[String: Any]] = (1...300).map {
            ["kind": "tool_call", "id": "c\($0)", "seq": $0, "title": "t\($0)", "tool_kind": "edit", "status": "completed",
             "content": Array(repeating: diff, count: 12)]
        }
        let data = try JSONSerialization.data(withJSONObject: ["agent": "a", "events": cards])
        let events = try JSONDecoder().decode(JSONValue.self, from: data)
        let host = PaneRuntime.Host(feed: { name, _ in
            PaneRuntime.FeedRead(value: name == "wheel.agent.transcript" ? events : .null)
        })
        let source = try String(contentsOf: Self.package.appendingPathComponent("main.luau"), encoding: .utf8)
        let runtime = try PaneRuntime(source: source, modules: Self.modules(), host: host)
        let list = try runtime.view(.object(["pane": .string("p3")])).children[1]
        #expect(list.children.count > 1 && list.children.count < 300)
        #expect(Self.texts(list.children.last!).contains("t300"))
        #expect(Self.texts(list).contains("… 4 more items"))
    }

    /// A transcript the test changes between flushes, read with key "t".
    final class Live { var events: JSONValue; init(_ e: JSONValue) { events = e } }

    static func live(_ live: Live) throws -> PaneRuntime {
        let host = PaneRuntime.Host(feed: { name, _ in
            name == "wheel.agent.transcript" ? PaneRuntime.FeedRead(value: live.events, key: "t") : PaneRuntime.FeedRead(value: .null)
        })
        let source = try String(contentsOf: package.appendingPathComponent("main.luau"), encoding: .utf8)
        return try PaneRuntime(source: source, modules: modules(), host: host)
    }

    static func replacing(_ v: JSONValue, event i: Int, field: String, with value: JSONValue) -> JSONValue {
        guard case var .object(o) = v, case var .array(events)? = o["events"], case var .object(e) = events[i] else { return v }
        e[field] = value
        events[i] = .object(e)
        o["events"] = .array(events)
        return .object(o)
    }

    @Test func aStreamedTokenWritesOneTextAndRunsNoView() throws {
        let feed = Live(try Self.json(Self.transcript))
        let runtime = try Self.live(feed)
        let tree = try runtime.view(.object(["pane": .string("p3")]))
        #expect(runtime.mounted)
        let reply = try #require(tree.children[1].children[1].handle)
        // the reply grows in place, as wheeld's fold replaces the last text event
        feed.events = Self.replacing(feed.events, event: 2, field: "text", with: .string("On it. Reading a.rs"))
        #expect(try runtime.flush(changed: "feed:t").ops == [.set(node: reply, prop: "text", value: .string("On it. Reading a.rs"))])
        #expect(runtime.viewRuns == 1)
    }

    @Test func aToolUpdateSwapsOneCard() throws {
        let feed = Live(try Self.json(Self.transcript))
        let runtime = try Self.live(feed)
        let tree = try runtime.view(.object(["pane": .string("p3")]))
        let list = try #require(tree.children[1].handle)
        let kept = tree.children[1].children.compactMap(\.handle)
        // a later tool_update of c1, as wheeld appends it
        guard case var .object(o) = feed.events, case var .array(events)? = o["events"] else { return }
        events.append(try Self.json(#"{"kind":"tool_update","id":"c1","status":"failed","seq":9}"#))
        o["events"] = .array(events)
        feed.events = .object(o)
        let ops = try runtime.flush(changed: "feed:t").ops
        #expect(ops.count == 1)
        guard case let .children(node, children)? = ops.first else { Issue.record("\(ops)"); return }
        #expect(node == list)
        // every row but the card is kept by handle; the card is sent whole
        #expect(children.count == 6)
        #expect(children.filter(\.keep).compactMap(\.handle) == kept.enumerated().filter { $0.offset != 3 }.map(\.element))
        #expect(Self.texts(children[3]).contains("failed"))
        #expect(runtime.viewRuns == 1)
    }
}
