import Foundation
import Testing
@testable import WheelKit

@Suite struct TypedAddressTests {
    static let fp = String(repeating: "ab", count: 32)
    static let held = SavedHost(Pairing(url: URL(string: "wss://box:7421/ws")!, token: "t", certSha256: fp))

    @Test func readsAnHttpsAddress() throws {
        #expect(try TypedAddress.read(" https://other ", among: [Self.held]).absoluteString == "https://other")
        #expect(try TypedAddress.read("https://box:9", among: [Self.held]).port == 9)
    }

    @Test(arguments: [
        ("", TypedAddress.Invalid.notAnAddress), ("box", .notAnAddress), ("https://", .notAnAddress),
        ("ssh://me@box", .ssh), ("https://n.tail1.ts.net", .tailnet),
        ("https://BOX", .saved(label: "box")), ("wss://box:7421/ws", .saved(label: "box")),
    ])
    func saysWhatIsWrong(text: String, why: TypedAddress.Invalid) {
        #expect(throws: why) { try TypedAddress.read(text, among: [Self.held]) }
    }

    @Test func dialsTheTypedAddressOnTheCodesPortWhenItNamesNone() {
        let code = Pairing(url: URL(string: "wss://100.1.2.3:7421/ws")!, token: "t", certSha256: Self.fp)
        #expect(code.dialing(URL(string: "https://mybox.local")!).url.absoluteString == "wss://mybox.local:7421/ws")
        #expect(code.dialing(URL(string: "wss://mybox:9/x")!).url.absoluteString == "wss://mybox:9/ws")
        #expect(code.dialing(URL(string: "https://[::1]")!).url.absoluteString == "wss://[::1]:7421/ws")
    }
}
