import Foundation
import Testing
import WheelKit
@testable import WheelUI

/// A plugin pane on server `a` reading and acting on its plugin on server `b` through `b`'s relay: the read and the
/// action go out on `b`'s connection as the plugin address, the answers come back to the pane, a refusal reaches every
/// pane reading that feed, and nothing goes to `a`.
@MainActor @Suite struct PluginRemoteRelayTests {
    static let script = """
    return {
        init = function(previous) return previous or {} end,
        update = function(state, msg)
            if msg.type == "go" then wheel.action("wheel.remote", { server = "b", action = "p.go", args = { n = 1 } }) end
            if msg.action == "wheel.remote" then state.said = if msg.error then "failed: " .. msg.error else "done " .. tostring(msg.result.ok) end
            if msg.type == "show" then wheel.action("wheel.show", { server = "b", pane = "p9" }) end
            if msg.action == "wheel.show" then state.said = if msg.error then "not shown: " .. msg.error else "shown " .. msg.result.pane .. " on " .. msg.result.server end
        end,
        view = function(state, data)
            local servers = data.feed("wheel.servers")
            local f = data.feed("wheel.remote", { server = "b", feed = "p.f", params = { k = 1 } })
            return ui.Column{
                ui.Text("servers " .. tostring(if servers == nil then 0 else #servers)),
                ui.Text("feed " .. tostring(if f == nil then "nil" else f.n)),
                ui.Button{ child = ui.Text("Go"), action = { type = "go" } },
                ui.Button{ child = ui.Text("Show"), action = { type = "show" } },
                ui.Text(state.said or "none"),
            }
        end,
    }
    """

    final class Wire {
        var sent: [ClientMsg] = []
        var req: UInt64 = 0
    }

    func msg(_ text: String) throws -> ServerMsg { try ServerMsg.decode(text) }

    func link(_ pane: String, home: Wire, relay: PluginRemoteRelay) throws -> PluginPaneLink {
        let l = PluginPaneLink(pane: pane, context: ["pane": .string(pane), "plugin": .string("p"), "plugin_pane": .string("c")], server: "a",
                               send: { home.sent.append($0) }, nextReq: { home.req += 1; return home.req })
        l.servers = { .array([.object(["server": .string("a"), "name": .string("dev"), "up": .bool(true), "here": .bool(true)]),
                              .object(["server": .string("b"), "name": .string("mac"), "up": .bool(true), "here": .bool(false)])]) }
        l.relay = { $0 == "b" ? relay : nil }
        l.start()
        let body = try JSONSerialization.data(withJSONObject: ["ev": "plugin_source", "req": 1, "pane": pane, "plugin": "p", "plugin_pane": "c", "chunk": "p/main.luau", "source": Self.script])
        #expect(l.handle(try msg(String(decoding: body, as: UTF8.self))))
        return l
    }

    func texts(_ link: PluginPaneLink) -> [String] { link.plugin.componentTexts.compactMap { $0["text"] } }

    @Test func aPaneReadsAndActsOnAnotherServerThroughItsRelay() async throws {
        let (home, other) = (Wire(), Wire())
        let relay = PluginRemoteRelay(name: { "mac" }, send: { other.sent.append($0) }, nextReq: { other.req += 1; return other.req })
        relay.connectedAgain()
        let pane = try link("p1", home: home, relay: relay)
        try await Task.sleep(for: .milliseconds(50))
        #expect(texts(pane).first == "servers 2")
        #expect(other.sent == [.feedSubscribe(req: 1, pane: "plugin:p/c", feed: "p.f", params: .object(["k": .number(1)]))])
        #expect(!home.sent.contains { if case .feedSubscribe = $0 { return true }; return false }, "nothing goes to the pane's own server")

        #expect(relay.handle(try msg(#"{"ev":"feed_update","req":1,"pane":"plugin:p/c","feed":"p.f","params":{"k":1},"value":{"n":5}}"#)))
        #expect(texts(pane).contains("feed 5"))

        #expect(pane.plugin.press(component: "root/Button0"))
        #expect(other.sent.last == .pluginAction(req: 2, pane: "plugin:p/c", action: "p.go", args: .object(["n": .number(1)])))
        #expect(relay.handle(try msg(#"{"ev":"plugin_action","req":2,"pane":"plugin:p/c","action":"p.go","result":{"ok":true}}"#)))
        #expect(texts(pane).last == "done true")
    }

    @Test func aRefusalReachesEveryPaneReadingThatFeed() async throws {
        let (home, other) = (Wire(), Wire())
        let relay = PluginRemoteRelay(name: { "mac" }, send: { other.sent.append($0) }, nextReq: { other.req += 1; return other.req })
        relay.connectedAgain()
        let first = try link("p1", home: home, relay: relay)
        let second = try link("p2", home: home, relay: relay)
        try await Task.sleep(for: .milliseconds(50))
        // The server answers with the latest reader's req; both panes hear it.
        #expect(relay.handle(try msg(#"{"ev":"error","req":2,"message":"plugin:p/c (p.c) may not read p.f"}"#)))
        #expect(first.plugin.error?.contains("may not read p.f") == true)
        #expect(second.plugin.error?.contains("may not read p.f") == true)
    }

    @Test func aDroppedLinkFailsWhatIsInFlightAndReadsAgainWhenItReturns() async throws {
        let (home, other) = (Wire(), Wire())
        let relay = PluginRemoteRelay(name: { "mac" }, send: { other.sent.append($0) }, nextReq: { other.req += 1; return other.req })
        relay.connectedAgain()
        let pane = try link("p1", home: home, relay: relay)
        try await Task.sleep(for: .milliseconds(50))
        #expect(pane.plugin.press(component: "root/Button0"))
        relay.dropped()
        #expect(texts(pane).last == "failed: lost the connection to mac")
        let before = other.sent.count
        relay.connectedAgain()
        #expect(other.sent.count == before + 1)
        if case let .feedSubscribe(_, address, feed, _)? = other.sent.last {
            #expect(address == "plugin:p/c" && feed == "p.f")
        } else {
            Issue.record("the read was not asked again: \(String(describing: other.sent.last))")
        }
    }

    @Test func aPaneShowsAPaneOfAnotherServerThroughTheDevice() async throws {
        let (home, other) = (Wire(), Wire())
        let relay = PluginRemoteRelay(name: { "mac" }, send: { other.sent.append($0) }, nextReq: { other.req += 1; return other.req })
        let pane = try link("p1", home: home, relay: relay)
        var asked: [String] = []
        pane.reveal = { server, target in asked.append("\(server)/\(target)"); return nil }
        let before = (home.sent.count, other.sent.count)
        #expect(pane.plugin.press(component: "root/Button1"))
        try await Task.sleep(for: .milliseconds(50))
        #expect(asked == ["b/p9"])
        #expect(texts(pane).last == "shown p9 on b")
        #expect((home.sent.count, other.sent.count) == before, "showing a pane asks neither server")

        pane.reveal = { _, _ in "mac has no pane p9" }
        #expect(pane.plugin.press(component: "root/Button1"))
        try await Task.sleep(for: .milliseconds(50))
        #expect(texts(pane).last == "not shown: mac has no pane p9")
    }
}
