import Foundation
import Testing
@testable import WheelKit

@Suite struct PairingTests {
    static let fp = String(repeating: "ab", count: 32)

    @Test func theMacsPairingJSONParses() throws {
        let info = RemoteInfo(listen: "0.0.0.0:7430", addresses: ["10.0.0.2"], port: 7430, fingerprint: Self.fp, problem: nil)
        let p = try Pairing.parse(info.pairing(address: "10.0.0.2", token: "t0k"))
        #expect(p.url.absoluteString == "wss://10.0.0.2:7430/ws")
        #expect(p.token == "t0k")
        #expect(p.certSha256 == Self.fp)
    }

    @Test func badCodesAreRefusedWithTheirReason() {
        #expect(throws: Pairing.Invalid.notJSON) { try Pairing.parse("hello") }
        #expect(throws: Pairing.Invalid.notSecure) { try Pairing.parse(#"{"url":"ws://h:1/ws","token":"t","cert_sha256":"\#(Self.fp)"}"#) }
        #expect(throws: Pairing.Invalid.noToken) { try Pairing.parse(#"{"url":"wss://h:1/ws","token":"","cert_sha256":"\#(Self.fp)"}"#) }
        #expect(throws: Pairing.Invalid.badFingerprint) { try Pairing.parse(#"{"url":"wss://h:1/ws","token":"t","cert_sha256":"ab12"}"#) }
    }

    @Test func aPinMatchesOnlyItsOwnCertificate() {
        let der = Data("certificate".utf8)
        let p = Pairing(url: URL(string: "wss://h:1/ws")!, token: "t", certSha256: Pairing.fingerprint(of: der).uppercased())
        #expect(p.pins(certificate: der))
        #expect(!p.pins(certificate: Data("other".utf8)))
    }

    @Test func aGridReadsLeftToRightThenDown() {
        func pane(_ id: String) -> Node { .pane(id: id, kind: .empty) }
        let tree = Node.split(id: "s", axis: .horizontal, ratio: 0.5,
                              a: .split(id: "l", axis: .vertical, ratio: 0.5, a: pane("tl"), b: pane("bl")),
                              b: .split(id: "r", axis: .vertical, ratio: 0.5, a: pane("tr"), b: pane("br")))
        #expect(tree.panes.map(\.id) == ["tl", "bl", "tr", "br"])
        #expect(tree.readingOrder.map(\.id) == ["tl", "tr", "bl", "br"])
    }

    /// The phone's list of hosts: a second server is added, pairing one again at a new address adds
    /// that address to it by its id, and a code with no id yet is matched by address.
    @Test func keepsOneEntryPerServer() {
        let fp = String(repeating: "a", count: 64)
        let mac = Pairing(url: URL(string: "wss://10.0.0.1:7433/ws")!, token: "c1", certSha256: fp, server: "mac")
        let dev = Pairing(url: URL(string: "wss://10.0.0.2:7433/ws")!, token: "c2", certSha256: fp, server: "dev")
        let list = [SavedHost(mac)].keeping(dev)
        #expect(list.map(\.server) == ["mac", "dev"])
        let moved = Pairing(url: URL(string: "wss://100.64.0.9:7433/ws")!, token: "c3", certSha256: fp, server: "mac")
        let again = list.keeping(moved)
        #expect(again.map(\.server) == ["mac", "dev"])
        #expect(again[0].addresses.map(\.url) == [mac.url, moved.url])
        #expect(again[0].answered == moved.url)
        #expect(again[0].addresses.map(\.token) == ["c3", "c3"])
        let unnamed = Pairing(url: dev.url, token: "c4", certSha256: fp)
        let renewed = list.keeping(unnamed)
        #expect(renewed.map(\.server) == ["mac", "dev"])
        #expect(renewed[1].addresses.map(\.token) == ["c4"])
    }

    @Test func anAddressNamesItsRoute() {
        let route = { HostRoute.of(URL(string: $0)!) }
        #expect(route("ssh://me@box:2222") == .ssh)
        #expect(route("https://wheel-mac.tail1234.ts.net") == .tailnet)
        #expect(route("wss://Wheel-Mac.Tail1234.TS.NET:443/ws") == .tailnet)
        #expect(route("wss://10.0.0.2:7430/ws") == .https)
        #expect(route("https://ts.net.example.com") == .https)
        #expect(route("ftp://box") == nil)
    }

    /// Dialling starts at the address that answered last, then walks the rest in order, wrapping,
    /// past routes this app cannot dial.
    @Test func dialsFromTheAddressThatAnswered() {
        let address = { (url: String) in HostAddress(route: HostRoute.of(URL(string: url)!)!, url: URL(string: url)!, token: "t", certSha256: "ab") }
        var host = SavedHost(server: "mac", label: "mac", addresses: ["ssh://me@a", "wss://b/ws", "https://n.t.ts.net", "wss://c/ws"].map(address))
        #expect(host.next(after: nil)?.url.absoluteString == "wss://b/ws")
        host.answered = URL(string: "wss://c/ws")
        #expect(host.order.map(\.url.absoluteString) == ["wss://c/ws", "ssh://me@a", "wss://b/ws", "https://n.t.ts.net"])
        #expect(host.next(after: nil)?.url.absoluteString == "wss://c/ws")
        #expect(host.next(after: URL(string: "wss://c/ws"))?.url.absoluteString == "wss://b/ws")
        #expect(host.next(after: URL(string: "wss://b/ws"))?.url.absoluteString == "https://n.t.ts.net")
        #expect(host.next(after: URL(string: "https://n.t.ts.net"))?.url.absoluteString == "wss://c/ws")
        #expect(host.next(after: URL(string: "wss://b/ws"))?.pairing(server: "mac")?.token == "t")
        // A tailnet node pins nothing, whatever the address holds.
        #expect(host.next(after: URL(string: "wss://b/ws"))?.pairing(server: "mac")?.certSha256 == nil)
        #expect(SavedHost(server: nil, label: "a", addresses: [address("ssh://me@a")]).next(after: nil) == nil)
    }

    /// A tailnet node pairs with no code at its `/ws`, pins no certificate, and keeps its own
    /// credential beside the remote listener's: neither opens the other's door.
    @Test func aTailnetNodeKeepsItsOwnCredential() throws {
        let typed = URL(string: "https://wheel-dev.tail2f835a.ts.net")!
        let start = try #require(Pairing.tailnet(typed))
        #expect(start.url.absoluteString == "wss://wheel-dev.tail2f835a.ts.net/ws")
        #expect(start.certSha256 == nil && start.token.isEmpty)
        #expect(Pairing.tailnet(URL(string: "https://10.0.0.2")!) == nil)
        #expect(!start.pins(certificate: Data([1, 2, 3])))
        let fp = String(repeating: "ab", count: 32)
        let https = Pairing(url: URL(string: "wss://100.93.104.23:7430/ws")!, token: "remote", certSha256: fp, server: "dev")
        let tailnet = Pairing(url: start.url, token: "node", certSha256: nil, server: "dev")
        let list = ([] as [SavedHost]).keeping(https).keeping(tailnet)
        #expect(list.count == 1)
        #expect(list[0].addresses.map(\.route) == [.https, .tailnet])
        #expect(list[0].addresses.map(\.token) == ["remote", "node"])
        #expect(list[0].addresses.map(\.certSha256) == [fp, nil])
        #expect(list[0].answered == tailnet.url)
        #expect(list[0].next(after: nil)?.pairing(server: "dev") == tailnet)
        // A pairing code never comes without its certificate's fingerprint.
        #expect(throws: Pairing.Invalid.badFingerprint) { try Pairing.parse(#"{"url":"wss://box/ws","token":"t"}"#) }
    }

    /// A wheeld whose status names another server is still routed by the id it paired with.
    @Test func theKeptIdWinsOverTheReportedOne() {
        let kept = SavedHost(server: "mine", label: "a", addresses: [])
        let unnamed = SavedHost(server: nil, label: "a", addresses: [])
        let paired = Pairing(url: URL(string: "wss://a/ws")!, token: "t", certSha256: nil, server: "mine")
        #expect(SavedHost.serverId(saved: kept, pairing: nil, reported: "other") == "mine")
        #expect(SavedHost.serverId(saved: unnamed, pairing: paired, reported: "other") == "mine")
        #expect(SavedHost.serverId(saved: unnamed, pairing: nil, reported: "said") == "said")
        #expect(SavedHost.serverId(saved: unnamed, pairing: nil, reported: "") == nil)
    }

    /// Reordering the machines puts the kept list in the new order; a host the order leaves out stays last.
    @Test func ordersHostsLikeTheGivenList() {
        let host = { (id: String) in SavedHost(server: id, label: id, addresses: []) }
        let list = ["mac", "linux", "dev", "spare"].map(host)
        #expect(list.ordered(like: ["dev", "mac", "linux"].map(host)).map(\.label) == ["dev", "mac", "linux", "spare"])
        #expect(list.ordered(like: []).map(\.label) == ["mac", "linux", "dev", "spare"])
    }
}
