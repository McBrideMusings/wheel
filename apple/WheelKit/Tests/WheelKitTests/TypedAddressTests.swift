import Foundation
import Testing
@testable import WheelKit

@Suite struct TypedAddressTests {
    static let fp = String(repeating: "ab", count: 32)
    static let held = SavedHost(Pairing(url: URL(string: "wss://box:7421/ws")!, token: "t", certSha256: fp))
    static let node = SavedHost(Pairing(url: URL(string: "wss://node.tail1.ts.net/ws")!, token: "c", certSha256: nil))

    @Test func readsAnHttpsAddress() throws {
        #expect(try TypedAddress.read(" https://other ", among: [Self.held]).absoluteString == "https://other")
        #expect(try TypedAddress.read("https://box:9", among: [Self.held]).port == 9)
    }

    /// A tailnet address is read, not refused; the same node over another route is a new address.
    @Test func readsATailnetAddress() throws {
        let url = try TypedAddress.read("https://wheel-dev.tail2f835a.ts.net", among: [Self.held, Self.node])
        #expect(HostRoute.of(url) == .tailnet)
        #expect(try TypedAddress.read("https://node", among: [Self.node]).host() == "node")
    }

    @Test(arguments: [
        ("", TypedAddress.Invalid.notAnAddress), ("box", .notAnAddress), ("https://", .notAnAddress),
        ("ssh://me@box", .ssh), ("https://Node.tail1.ts.net", .saved(label: "node.tail1.ts.net")),
        ("https://BOX", .saved(label: "box")), ("wss://box:7421/ws", .saved(label: "box")),
    ])
    func saysWhatIsWrong(text: String, why: TypedAddress.Invalid) {
        #expect(throws: why) { try TypedAddress.read(text, among: [Self.held, Self.node]) }
    }

    @Test func dialsTheTypedAddressOnTheCodesPortWhenItNamesNone() {
        let code = Pairing(url: URL(string: "wss://100.1.2.3:7421/ws")!, token: "t", certSha256: Self.fp)
        #expect(code.dialing(URL(string: "https://mybox.local")!).url.absoluteString == "wss://mybox.local:7421/ws")
        #expect(code.dialing(URL(string: "wss://mybox:9/x")!).url.absoluteString == "wss://mybox:9/ws")
        #expect(code.dialing(URL(string: "https://[::1]")!).url.absoluteString == "wss://[::1]:7421/ws")
    }
}
